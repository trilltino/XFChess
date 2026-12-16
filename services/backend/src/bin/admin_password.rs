//! Prints the `ADMIN_USERS` entry for an admin account.
//!
//!   cargo run -p backend --bin admin_password -- <name>
//!
//! Asks for the password twice without showing it, then prints a line for the backend's `.env`.
//! A password piped in (`... | admin_password <name>`) is read once from stdin instead, so a
//! script can set one without a terminal; nothing is echoed either way.
//! Several accounts share one value, separated by `;`. Restart the backend after changing it;
//! a changed password ends that account's open sessions.

use anyhow::{bail, Context as _};
use backend::infrastructure::admin_session::{hash_password, valid_name};
use std::io::{BufRead as _, IsTerminal as _};

const MIN_PASSWORD_CHARS: usize = 12;
const MAX_PASSWORD_BYTES: usize = 1024;

fn main() -> anyhow::Result<()> {
    let name = std::env::args()
        .nth(1)
        .context("usage: admin_password <name>")?;
    if !valid_name(&name) {
        bail!("an admin name is 1-32 letters, digits, '_', '-' or '.'");
    }

    let password = if std::io::stdin().is_terminal() {
        let term = console::Term::stderr();
        term.write_str("Password: ")?;
        let password = term.read_secure_line()?;
        term.write_str("Repeat it: ")?;
        if term.read_secure_line()? != password {
            bail!("the two passwords are different");
        }
        password
    } else {
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .context("read the password from stdin")?;
        line.trim_end_matches(['\r', '\n']).to_string()
    };
    if password.chars().count() < MIN_PASSWORD_CHARS {
        bail!("use at least {MIN_PASSWORD_CHARS} characters");
    }
    if password.len() > MAX_PASSWORD_BYTES {
        bail!("use at most {MAX_PASSWORD_BYTES} bytes");
    }

    let hash = hash_password(&password).map_err(anyhow::Error::msg)?;
    eprintln!("\nPut this line in the backend's .env (keep the single quotes), then restart it:\n");
    println!("ADMIN_USERS='{name}:{hash}'");
    Ok(())
}
