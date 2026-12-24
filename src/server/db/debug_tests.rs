//! A type of the data layer that holds a sealed secret prints none of it, so that a `{:?}` in a
//! log line or in a failed assertion cannot leak it. A derived `Debug` prints a `Vec<u8>` byte
//! by byte: these fail on it.

use super::entity::{github_app, registration_tokens, users};
use super::{forge, github, jenkins};

/// How a derived `Debug` would print these bytes: `[241, 242, 243, 244]`.
const SEALED: [u8; 4] = [241, 242, 243, 244];

fn says_nothing_of_it(shown: &str) {
    assert!(shown.contains("[redacted]"), "{shown}");
    for byte in SEALED {
        assert!(!shown.contains(&byte.to_string()), "{shown}");
    }
}

#[test]
fn the_sealed_github_key_is_not_printed() {
    let shown = format!(
        "{:?}",
        github::Credentials {
            client_id: "Iv1.client".into(),
            private_key: SEALED.to_vec(),
        }
    );
    says_nothing_of_it(&shown);
    assert!(
        shown.contains("Iv1.client"),
        "what is not secret is shown: {shown}"
    );
}

#[test]
fn the_sealed_hook_secret_is_not_printed() {
    let shown = format!(
        "{:?}",
        forge::Hook {
            project: 7,
            forge: "github".into(),
            secret: SEALED.to_vec(),
        }
    );
    says_nothing_of_it(&shown);
    assert!(shown.contains("github"), "{shown}");
}

#[test]
fn the_sealed_jenkins_token_is_not_printed() {
    let connection = |token_sealed| jenkins::Connection {
        id: 3,
        name: "main".into(),
        base_url: "https://jenkins.example".into(),
        username: "ci".into(),
        token_sealed,
        ca_pem: String::new(),
        allow_plain_http: false,
    };
    let shown = format!("{:?}", connection(Some(SEALED.to_vec())));
    says_nothing_of_it(&shown);
    assert!(shown.contains("jenkins.example"), "{shown}");
    // No token at all is not a secret, and says so.
    assert!(format!("{:?}", connection(None)).contains("token_sealed: None"));
}

/// The generated models: a column that holds a secret (a sealed BLOB, or the hash of a password
/// or a token) is `[redacted]` in the `Debug` that the generator writes for its table.
#[test]
fn a_generated_model_prints_none_of_its_secret_columns() {
    let shown = format!(
        "{:?}",
        github_app::Model {
            id: 1,
            github_app_id: 2,
            slug: "the-app".into(),
            github_client_id: "Iv1.client".into(),
            private_key: SEALED.to_vec(),
        }
    );
    says_nothing_of_it(&shown);
    assert!(
        shown.contains("the-app") && shown.contains("Iv1.client"),
        "{shown}"
    );

    let hash = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$aGFzaGJ5dGVz";
    let shown = format!(
        "{:?}",
        users::Model {
            id: 1,
            password_hash: hash.into(),
            email: "ada@example.invalid".into(),
            name: "Ada".into(),
            is_admin: false,
            disabled: false,
        }
    );
    assert!(
        shown.contains("ada") && shown.contains("[redacted]"),
        "{shown}"
    );
    assert!(
        !shown.contains("argon2id") && !shown.contains("aGFzaGJ5dGVz"),
        "{shown}"
    );

    let shown = format!(
        "{:?}",
        registration_tokens::Model {
            token_hash: "hash-of-a-token".into(),
            restricted: false,
            pool: "build".into(),
            expires_at: 9,
        }
    );
    assert!(
        shown.contains("[redacted]") && !shown.contains("hash-of-a-token"),
        "{shown}"
    );
}
