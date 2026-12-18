//! `cargo x licenses`: checks the licence of every crate compiled into the shipped binaries
//! (`cueframe-studio` and `cueframe`) on every target, and fails on one that is missing, not on
//! the allowed list, or only available under a copyleft licence. docs/Licensing.md explains the
//! list; components outside Cargo (`ffmpeg`, the voice engine, model weights) are tracked there.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};

/// Permissive licences: fine in a closed-source app with their notices.
const PERMISSIVE: [&str; 13] = [
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "Unicode-3.0",
    "Unlicense",
    "CC0-1.0",
    "0BSD",
    "BSL-1.0",
    "NCSA",
    "MPL-2.0",
];
/// Binaries that ship.
const SHIPPED: [&str; 2] = ["cueframe-studio", "cueframe-cli"];

/// Whether an SPDX expression can be taken under allowed licences only: one alternative of each
/// `OR` whose `AND` parts are all allowed. `X WITH exception` counts as `X`; `/` is an old `OR`.
pub fn allowed(expression: &str) -> bool {
    let spaced = expression
        .replace('(', " ( ")
        .replace(')', " ) ")
        .replace('/', " OR ");
    let tokens: Vec<&str> = spaced.split_whitespace().collect();
    let mut at = 0;
    let ok = or(&tokens, &mut at);
    ok == Some(true) && at == tokens.len()
}

fn or(tokens: &[&str], at: &mut usize) -> Option<bool> {
    let mut any = and(tokens, at)?;
    while tokens.get(*at) == Some(&"OR") {
        *at += 1;
        any |= and(tokens, at)?;
    }
    Some(any)
}

fn and(tokens: &[&str], at: &mut usize) -> Option<bool> {
    let mut all = term(tokens, at)?;
    while tokens.get(*at) == Some(&"AND") {
        *at += 1;
        all &= term(tokens, at)?;
    }
    Some(all)
}

fn term(tokens: &[&str], at: &mut usize) -> Option<bool> {
    let token = *tokens.get(*at)?;
    *at += 1;
    let ok = if token == "(" {
        let inner = or(tokens, at)?;
        (tokens.get(*at) == Some(&")")).then_some(())?;
        *at += 1;
        inner
    } else {
        PERMISSIVE.contains(&token)
    };
    if tokens.get(*at) == Some(&"WITH") {
        *at += 2;
    }
    Some(ok)
}

/// Every third-party crate in the shipped graph and its licence, by `name version`.
fn shipped() -> Result<BTreeMap<String, String>> {
    let mut args = vec![
        "tree", "--edges", "normal", "--target", "all", "--prefix", "none",
    ];
    for name in SHIPPED {
        args.extend(["--package", name]);
    }
    args.extend(["--format", "{p}|{l}"]);
    let output = crate::command("cargo", &args)
        .output()
        .context("Could not run cargo tree")?;
    if !output.status.success() {
        bail!(
            "cargo tree failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let mut crates = BTreeMap::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((package, licence)) = line.split_once('|') else {
            continue;
        };
        // Our own crates (path dependencies) are the product itself.
        if package.contains(" (/") || package.contains(":\\") {
            continue;
        }
        crates.insert(
            package.trim().to_owned(),
            licence.trim_end_matches("(*)").trim().to_owned(),
        );
    }
    Ok(crates)
}

pub fn licenses() -> Result<()> {
    let crates = shipped()?;
    let mut by_licence: BTreeMap<&str, usize> = BTreeMap::new();
    let mut blockers = Vec::new();
    for (package, licence) in &crates {
        *by_licence.entry(licence).or_default() += 1;
        if licence.is_empty() {
            blockers.push(format!(
                "{package}: no SPDX licence (check its licence file)"
            ));
        } else if !allowed(licence) {
            blockers.push(format!("{package}: {licence}"));
        }
    }
    println!("{} third-party crates ship:", crates.len());
    for (licence, count) in &by_licence {
        println!("  {count:>4}  {licence}");
    }
    if !blockers.is_empty() {
        bail!(
            "Release blockers: these crates are not under a licence docs/Licensing.md allows:\n  {}",
            blockers.join("\n  ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::allowed;

    #[test]
    fn copyleft_only_crates_are_refused_and_dual_licensed_ones_pass() {
        for ok in [
            "MIT",
            "MIT OR Apache-2.0",
            "MIT/Apache-2.0",
            "Apache-2.0 OR GPL-2.0-only",
            "MIT OR Apache-2.0 OR LGPL-2.1-or-later",
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
            "MPL-2.0",
        ] {
            assert!(allowed(ok), "{ok}");
        }
        for blocked in [
            "GPL-3.0-only",
            "AGPL-3.0-or-later",
            "LGPL-2.1-or-later",
            "MIT AND GPL-3.0-only",
            "CC-BY-NC-4.0",
            "",
            "(MIT",
            "UNLICENSED",
        ] {
            assert!(!allowed(blocked), "{blocked}");
        }
    }
}
