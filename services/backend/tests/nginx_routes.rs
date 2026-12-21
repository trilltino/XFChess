//! Every route the server serves must reach it through nginx. `infra/ops/nginx/routes.conf`
//! sends only the paths it lists to the server and everything else to the website, which
//! answers any path with its page: a route missing there fails in production with a web
//! page instead of an error, while every test that calls the server directly passes.
//! (The game's fair play routes shipped that way on 18 December 2026.)
//!
//! The routes come from `scripts/coverage/manifests/backend-routes.json`, which
//! `node scripts/coverage/routes.mjs backend` keeps in step with the router.

use anyhow::{bail, Context as _, Result};
use regex::Regex;
use std::path::PathBuf;

/// Served to clients under `/api/tournament(s)`; the bare paths belong to the website.
const WEBSITE_ON_PURPOSE: &[&str] = &["/tournament/", "/tournaments"];

/// The website's own pages, which must not be sent to the server.
const WEBSITE_PAGES: &[&str] = &[
    "/",
    "/home",
    "/play",
    "/features",
    "/how-to-play",
    "/tournaments",
];

#[derive(Debug, PartialEq)]
enum Target {
    Server,
    Website,
    Blocked,
    Other,
}

struct Location {
    modifier: String,
    pattern: String,
    target: Target,
}

fn repo_file(relative: &str) -> Result<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))
}

fn locations(conf: &str) -> Result<Vec<Location>> {
    let block = Regex::new(r"(?ms)^location\s+(=|~|\^~)?\s*(\S+)\s*\{(.*?)\}")?;
    Ok(block
        .captures_iter(conf)
        .map(|c| {
            let body = c.get(3).map_or("", |m| m.as_str());
            let pattern = c.get(2).map_or("", |m| m.as_str()).to_string();
            let target = if body.contains("xfchess-proxy.conf") {
                Target::Server
            } else if body.contains("return 444") {
                Target::Blocked
            } else if body.contains("try_files") {
                Target::Website
            } else {
                Target::Other
            };
            Location {
                modifier: c.get(1).map_or("", |m| m.as_str()).to_string(),
                pattern,
                target,
            }
        })
        .collect())
}

/// The location nginx picks for `path`: an exact match, else the longest prefix if it
/// is `^~`, else the first regular expression that matches, else the longest prefix.
fn pick<'a>(locations: &'a [Location], path: &str) -> Result<Option<&'a Location>> {
    if let Some(exact) = locations
        .iter()
        .find(|l| l.modifier == "=" && l.pattern == path)
    {
        return Ok(Some(exact));
    }
    let prefix = locations
        .iter()
        .filter(|l| (l.modifier.is_empty() || l.modifier == "^~") && path.starts_with(&l.pattern))
        .max_by_key(|l| l.pattern.len());
    if let Some(p) = prefix.filter(|p| p.modifier == "^~") {
        return Ok(Some(p));
    }
    for l in locations.iter().filter(|l| l.modifier == "~") {
        if Regex::new(&l.pattern)
            .with_context(|| format!("nginx pattern {}", l.pattern))?
            .is_match(path)
        {
            return Ok(Some(l));
        }
    }
    Ok(prefix)
}

#[test]
fn every_server_route_reaches_the_server_through_nginx() -> Result<()> {
    let conf = repo_file("infra/ops/nginx/routes.conf")?;
    let locations = locations(&conf)?;
    let manifest: serde_json::Value = serde_json::from_str(&repo_file(
        "scripts/coverage/manifests/backend-routes.json",
    )?)?;
    let routes = manifest.as_array().context("the manifest is a list")?;
    let param = Regex::new(r"\{[^}]+\}")?;

    let mut lost = Vec::new();
    for route in routes {
        let path = route["path"].as_str().context("a route without a path")?;
        if WEBSITE_ON_PURPOSE.iter().any(|p| path.starts_with(p)) {
            continue;
        }
        let concrete = param.replace_all(path, "1");
        match pick(&locations, &concrete)?.map(|l| &l.target) {
            Some(Target::Server | Target::Blocked) => {}
            other => lost.push(format!("{path} -> {other:?}")),
        }
    }
    if !lost.is_empty() {
        bail!(
            "these server routes would get the website's page in production; add them to \
             infra/ops/nginx/routes.conf:\n{}",
            lost.join("\n")
        );
    }

    for page in WEBSITE_PAGES {
        let target = pick(&locations, page)?.map(|l| &l.target);
        if target != Some(&Target::Website) {
            bail!("the website page {page} goes to {target:?}, not the website");
        }
    }
    Ok(())
}
