//! Typed failures of the live join security steps.
//!
//! These errors never carry key material, ticket bytes, challenge scripts or
//! attestation payloads. They name the missing join-script field, the rule a
//! field broke, or the step that failed, so a caller can report a join
//! failure without leaking what it was protecting.

use std::fmt;

/// A failure in one of the join security steps.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SecurityError {
    /// A join-script field the step needs was absent.
    MissingField(&'static str),
    /// A join-script field was present but not usable.
    MalformedField {
        /// The join-script field name.
        field: &'static str,
        /// The rule it broke, without reproducing its value.
        rule: &'static str,
    },
    /// A sealed message did not authenticate, or its plaintext did not
    /// re-serialize to the sealed form.
    ///
    /// The variant is deliberately one value for both causes: telling a peer
    /// which check failed would be a decryption oracle.
    Authentication,
    /// A sealed message ended before its nonce, ciphertext or tag.
    Truncated {
        /// The framing element that ran out.
        what: &'static str,
        /// Bytes the element needed.
        needed: usize,
        /// Bytes that remained.
        available: usize,
    },
    /// A sealed or padded message would not fit the negotiated MTU.
    PayloadTooLarge {
        /// The message being built.
        what: &'static str,
        /// Its encoded length.
        length: usize,
        /// The largest accepted length.
        limit: usize,
    },
    /// The `0x9B` challenge program is valid-looking but uses a construct this
    /// solver does not implement.
    ChallengeUnsupported(&'static str),
    /// The `0x9B` challenge body is structurally invalid.
    ChallengeMalformed(&'static str),
    /// The `0x9B` challenge was not answered in time, or the server closed the
    /// session without accepting the answer.
    ChallengeFailed,
    /// The spawn attestation step is not implemented for the server's mode.
    AttestationUnsupported(&'static str),
    /// The operating system's random source failed.
    Entropy,
    /// A security step this configuration requires is unavailable.
    Unsupported(&'static str),
}

impl fmt::Display for SecurityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingField(field) => {
                write!(formatter, "the join script is missing {field}")
            }
            Self::MalformedField { field, rule } => {
                write!(formatter, "the join script's {field} is malformed: {rule}")
            }
            Self::Authentication => {
                formatter.write_str("the sealed join message did not authenticate")
            }
            Self::Truncated {
                what,
                needed,
                available,
            } => write!(
                formatter,
                "the sealed join message is truncated: {what} needs {needed} bytes, {available} remain"
            ),
            Self::PayloadTooLarge {
                what,
                length,
                limit,
            } => write!(
                formatter,
                "{what} is {length} bytes, over the {limit}-byte limit"
            ),
            Self::ChallengeUnsupported(rule) => {
                write!(formatter, "the join challenge uses an unsupported {rule}")
            }
            Self::ChallengeMalformed(rule) => {
                write!(formatter, "the join challenge is malformed: {rule}")
            }
            Self::ChallengeFailed => formatter.write_str("the join challenge was not accepted"),
            Self::AttestationUnsupported(mode) => {
                write!(formatter, "spawn attestation is not supported for {mode}")
            }
            Self::Entropy => {
                formatter.write_str("the operating system random source is unavailable")
            }
            Self::Unsupported(step) => write!(formatter, "{step} is not supported"),
        }
    }
}

impl std::error::Error for SecurityError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_name_the_step_without_payloads() {
        let error = SecurityError::MalformedField {
            field: "RandomSeed1",
            rule: "not 64 bytes",
        };
        let rendered = error.to_string();
        assert!(rendered.contains("RandomSeed1"), "{rendered}");
        assert!(rendered.contains("64"), "{rendered}");

        assert_eq!(
            SecurityError::Authentication.to_string(),
            "the sealed join message did not authenticate"
        );
    }
}
