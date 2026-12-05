//! Encrypting a backup to an age key and opening it again, classical
//! (`X25519`) or post-quantum (`mlkem768x25519`: X-Wing through HPKE), and
//! telling the two apart by a file's header (ADR-004). It names no
//! application and does no I/O of its own: the caller hands it readers and
//! writers. Written test first; see `tests/backups.rs`.
//!
//! - [`encrypt`] to one recipient, either kind; age itself refuses to mix the
//!   two kinds in one file.
//! - [`decrypt`] with one identity.
//! - [`file_kind`] from the start of a file, so a reader can refuse a
//!   classical backup once it has switched to post-quantum keys.
//! - [`recipient_kind`] and [`fingerprint`], so a recipient too long to check
//!   by eye is compared by its SHA-256.

use std::io::{Read, Write};
use std::str::FromStr as _;

/// Which kind of age key a file or recipient is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// X25519 alone: broken by a quantum computer.
    Classical,
    /// ML-KEM-768 with X25519 (X-Wing), age's `mlkem768x25519`.
    PostQuantum,
}

/// Everything refused. No variant carries a key.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not an age public key ({0}): an X25519 key starts age1, a post-quantum one age1pq1")]
    Recipient(String),
    #[error(
        "not an age secret key: an X25519 key starts AGE-SECRET-KEY-1, a post-quantum one AGE-SECRET-KEY-PQ-1"
    )]
    Identity,
    #[error("couldn't encrypt: {0}")]
    Encrypt(String),
    #[error("couldn't open it: {0}")]
    Decrypt(String),
    #[error("not an age file")]
    NotAge,
    #[error("the age header ends before its first recipient")]
    Truncated,
    #[error("an age file for a `{0}` key, neither X25519 nor post-quantum")]
    UnknownStanza(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

const CLASSICAL_TAG: &str = "X25519";
const POST_QUANTUM_TAG: &str = "mlkem768x25519";

/// Which kind `recipient` is, after checking it parses as that kind.
///
/// # Errors
/// [`Error::Recipient`] if it is neither.
// X25519 is deprecated in age 0.13, and meant to be: it stays only so a
// consumer moving to post-quantum keys can still encrypt to its old key until
// the switch, and old backups still open (ADR-004).
#[allow(deprecated)]
pub fn recipient_kind(recipient: &str) -> Result<Kind, Error> {
    let r = recipient.trim();
    if r.starts_with("age1pq1") {
        age::pq::Recipient::from_str(r).map_err(|e| Error::Recipient(e.to_string()))?;
        Ok(Kind::PostQuantum)
    } else {
        age::x25519::Recipient::from_str(r).map_err(|e| Error::Recipient(e.to_string()))?;
        Ok(Kind::Classical)
    }
}

/// Encrypt everything `input` holds to `recipient`, writing the age file to
/// `output`. Nothing is written for a recipient that doesn't parse.
///
/// # Errors
/// [`Error::Recipient`], or [`Error::Encrypt`] / [`Error::Io`] while writing.
#[allow(deprecated)]
pub fn encrypt(
    recipient: &str,
    input: &mut impl Read,
    output: &mut impl Write,
) -> Result<(), Error> {
    let r = recipient.trim();
    let pq;
    let x;
    let chosen: &dyn age::Recipient = match recipient_kind(r)? {
        Kind::PostQuantum => {
            pq = age::pq::Recipient::from_str(r).map_err(|e| Error::Recipient(e.to_string()))?;
            &pq
        }
        Kind::Classical => {
            x = age::x25519::Recipient::from_str(r).map_err(|e| Error::Recipient(e.to_string()))?;
            &x
        }
    };
    let encryptor = age::Encryptor::with_recipients(std::iter::once(chosen))
        .map_err(|e| Error::Encrypt(e.to_string()))?;
    let mut writer = encryptor.wrap_output(output)?;
    std::io::copy(input, &mut writer)?;
    writer.finish()?;
    Ok(())
}

/// Open the age file `input` with `identity`, writing the plaintext to
/// `output`. A file whose last chunk doesn't authenticate is refused; the
/// caller writes to a temporary place and keeps it only on success.
///
/// # Errors
/// [`Error::Identity`], [`Error::Decrypt`] (the wrong key, a damaged file), or
/// [`Error::Io`].
pub fn decrypt(identity: &str, input: impl Read, output: &mut impl Write) -> Result<(), Error> {
    let i = identity.trim();
    let pq;
    let x;
    let chosen: &dyn age::Identity = if i.starts_with("AGE-SECRET-KEY-PQ-1") {
        pq = age::pq::Identity::from_str(i).map_err(|_| Error::Identity)?;
        &pq
    } else if i.starts_with("AGE-SECRET-KEY-1") {
        x = age::x25519::Identity::from_str(i).map_err(|_| Error::Identity)?;
        &x
    } else {
        return Err(Error::Identity);
    };
    let decryptor = age::Decryptor::new(input).map_err(|e| Error::Decrypt(e.to_string()))?;
    let mut reader = decryptor
        .decrypt(std::iter::once(chosen))
        .map_err(|e| Error::Decrypt(e.to_string()))?;
    std::io::copy(&mut reader, output).map_err(|e| Error::Decrypt(e.to_string()))?;
    Ok(())
}

/// Which kind of key the age file starting with `start` is for, from the tag
/// of every recipient stanza in its header. A header with any other stanza, or
/// with both kinds, is refused rather than guessed.
///
/// # Errors
/// [`Error::NotAge`], [`Error::Truncated`] or [`Error::UnknownStanza`].
pub fn file_kind(start: &[u8]) -> Result<Kind, Error> {
    let text = String::from_utf8_lossy(start);
    // A line the input cuts off is unfinished, not a stanza: a half-read tag
    // must read as truncation, never as an unknown key.
    let whole = match text.rfind('\n') {
        Some(_) if text.contains("\n---") => &text[..],
        Some(end) => &text[..=end],
        None => return Err(Error::NotAge),
    };
    let mut lines = whole.split('\n');
    if lines.next() != Some("age-encryption.org/v1") {
        return Err(Error::NotAge);
    }
    let mut kind = None;
    let mut ended = false;
    for line in lines {
        if line.starts_with("---") {
            ended = true;
            break;
        }
        let Some(rest) = line.strip_prefix("-> ") else {
            continue;
        };
        let tag = rest.split(' ').next().unwrap_or_default();
        // age writes a random `<anything>-grease` stanza into headers so that
        // readers learn to skip what they don't know; it names no key.
        if tag.ends_with("-grease") {
            continue;
        }
        let this = match tag {
            CLASSICAL_TAG => Kind::Classical,
            POST_QUANTUM_TAG => Kind::PostQuantum,
            other => return Err(Error::UnknownStanza(other.to_owned())),
        };
        match kind {
            None => kind = Some(this),
            Some(k) if k == this => {}
            Some(_) => return Err(Error::UnknownStanza("both kinds".to_owned())),
        }
    }
    match (kind, ended) {
        (Some(k), true) => Ok(k),
        _ => Err(Error::Truncated),
    }
}

/// The SHA-256 of `recipient` without surrounding whitespace, lowercase hex:
/// how a recipient of 2,000 characters is compared by eye.
#[must_use]
pub fn fingerprint(recipient: &str) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(recipient.trim().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
