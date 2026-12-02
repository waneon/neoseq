//! Usernames, passwords, and opaque session tokens.

use super::AuthError;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

const PASSWORD_MAX_BYTES: usize = 1_024;

pub(super) fn normalize_username(value: &str) -> Result<String, AuthError> {
    let value = value.trim().to_ascii_lowercase();
    let mut characters = value.chars();
    if !(3..=64).contains(&value.len())
        || !characters
            .next()
            .is_some_and(|character| character.is_ascii_lowercase())
        || characters.any(|character| {
            !(character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '.' | '_' | '-'))
        })
    {
        return Err(AuthError::InvalidInput(
            "username must be 3-64 lowercase ASCII letters, digits, '.', '_' or '-'",
        ));
    }
    Ok(value)
}

pub(super) fn validate_password(value: &str) -> Result<(), AuthError> {
    if value.len() > PASSWORD_MAX_BYTES {
        Err(AuthError::InvalidInput(
            "password must be at most 1024 bytes",
        ))
    } else {
        Ok(())
    }
}

pub(super) async fn hash_password(value: &str) -> Result<String, AuthError> {
    let value = value.to_owned();
    tokio::task::spawn_blocking(move || hash_password_blocking(&value))
        .await
        .map_err(|_| AuthError::Unavailable)?
}

pub(super) fn hash_password_blocking(value: &str) -> Result<String, AuthError> {
    let mut salt = [0_u8; 16];
    getrandom::fill(&mut salt).map_err(|_| AuthError::Unavailable)?;
    let salt = SaltString::encode_b64(&salt).map_err(|_| AuthError::Unavailable)?;
    Argon2::default()
        .hash_password(value.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| AuthError::Unavailable)
}

pub(super) async fn verify_password(value: String, encoded: String) -> Result<bool, AuthError> {
    tokio::task::spawn_blocking(move || {
        let hash = PasswordHash::new(&encoded).map_err(|_| AuthError::Unavailable)?;
        Ok(Argon2::default()
            .verify_password(value.as_bytes(), &hash)
            .is_ok())
    })
    .await
    .map_err(|_| AuthError::Unavailable)?
}

pub(super) fn random_value(prefix: &str, bytes: usize) -> Result<String, AuthError> {
    let mut random = vec![0_u8; bytes];
    getrandom::fill(&mut random).map_err(|_| AuthError::Unavailable)?;
    Ok(format!("{prefix}{}", URL_SAFE_NO_PAD.encode(random)))
}

pub(super) fn token_digest(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(token.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames_are_small_unambiguous_identifiers() {
        assert_eq!(normalize_username(" Alice-1 ").unwrap(), "alice-1");
        assert!(normalize_username("한글").is_err());
        assert!(normalize_username("1alice").is_err());
    }

    #[tokio::test]
    async fn stored_argon2id_hashes_keep_verifying() {
        // Written by an independent Argon2id implementation with the stored
        // parameters; a library upgrade must not lock existing accounts out.
        let stored = "$argon2id$v=19$m=19456,t=2,p=1$mvyGmhimMo4i3Sk5xzhYIg$9OxFJXfUETN5YGUBpovtmLtBEDauNwjSFPe43xComow";
        assert!(
            verify_password("correct horse battery".into(), stored.into())
                .await
                .unwrap()
        );
        assert!(
            !verify_password("wrong".into(), stored.into())
                .await
                .unwrap()
        );
        let fresh = hash_password("correct horse battery").await.unwrap();
        assert!(fresh.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(
            verify_password("correct horse battery".into(), fresh)
                .await
                .unwrap()
        );
    }

    #[test]
    fn passwords_have_no_minimum_length_but_remain_bounded() {
        assert!(validate_password("").is_ok());
        assert!(validate_password("x").is_ok());
        assert!(validate_password(&"x".repeat(PASSWORD_MAX_BYTES)).is_ok());
        assert!(validate_password(&"x".repeat(PASSWORD_MAX_BYTES + 1)).is_err());
    }
}
