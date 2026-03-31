use std::collections::{BTreeSet, HashMap};

use anyhow::Result;
use dialoguer::Password;

use crate::path_spec::PathSpec;

pub fn collect_passwords(specs: &[&PathSpec]) -> Result<HashMap<String, String>> {
    let mut passwords = HashMap::new();
    let mut prompted = BTreeSet::new();

    for spec in specs {
        let Some(remote) = spec.remote() else {
            continue;
        };

        let endpoint_key = remote.endpoint_key();
        if prompted.insert(endpoint_key.clone()) {
            let password = Password::new()
                .with_prompt(format!("SSH password for {endpoint_key}"))
                .interact()?;
            passwords.insert(endpoint_key, password);
        }
    }

    Ok(passwords)
}
