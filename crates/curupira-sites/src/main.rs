//! `curupira-sites` — compile console profiles into an MCP tool bundle.
//!
//! This binary is **author-time**. curupira's server loads the bundle it writes
//! and never runs this; editing a profile means re-running `build`, which is a
//! deliberate, reviewable regeneration step rather than a hidden runtime read.

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use curupira_sites::toolgen::SiteTarget;
use curupira_sites::{Bundle, ConsoleProfile, DRIVER_JS, Profile};

#[derive(Parser)]
#[command(name = "curupira-sites", about = "Compile web-console profiles into MCP tools")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Compile every *.yaml profile in DIRS into a bundle.
    Build {
        /// Directories to scan for `*.yaml` / `*.yml` profiles.
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
        /// Where to write the bundle. `-` writes to stdout.
        #[arg(short, long, default_value = "sites.bundle.json")]
        out: String,
        /// Pretty-print the JSON.
        #[arg(long)]
        pretty: bool,
    },
    /// Parse and validate profiles without writing anything.
    Check {
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
    },
    /// Print the terminal driver payload verbatim.
    EmitDriver,
    /// Structure raw terminal output into JSON. Reads the output on stdin.
    ///
    /// The JSON API over the terminal: a command and its bytes go in, a typed
    /// record comes out, and the record says which shaper produced it.
    Shape {
        /// The command that produced the output — shapers claim on the COMMAND,
        /// because output-sniffing guesses.
        #[arg(long)]
        cmd: String,
        #[arg(long)]
        pretty: bool,
    },
    /// Rewrite a command to ask for machine-readable output where one exists.
    Prefer {
        #[arg(required = true)]
        cmd: Vec<String>,
    },
    /// Print the session-supervisor payload — keeps a terminal session alive in
    /// the background so callers can just send commands.
    EmitSupervisor,
    /// Print the read-only survey JS to evaluate in a page.
    EmitSurvey {
        /// Milliseconds of DOM quiet before surveying.
        #[arg(long, default_value_t = 300)]
        quiet_ms: u64,
        /// Give up waiting for quiet after this long and survey anyway,
        /// reporting settled:false.
        #[arg(long, default_value_t = 6000)]
        timeout_ms: u64,
    },
    /// Emit a READ-ONLY profile from a draft: pages and reads kept, every
    /// unreviewed control dropped.
    Curate {
        #[arg(required = true)]
        dir: PathBuf,
        #[arg(long)]
        id: String,
        /// URL substrings the curated profile may claim.
        #[arg(long = "match", required = true)]
        match_urls: Vec<String>,
    },
    /// Render a SKILL.md for each profile in DIRS.
    Skill {
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
        /// Write `<out>/site-<id>/SKILL.md` instead of printing.
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Fold survey JSON (an array, on stdin) into a DRAFT profile.
    Draft {
        #[arg(long)]
        id: String,
        #[arg(long)]
        base_url: String,
    },
    /// List what a bundle would expose, for review.
    List {
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
    },

    /// Show the qualifying test suite each site carries — the cases the MCP server
    /// runs per-site. Compiles the profiles, so it also fails loudly if a test
    /// names a page or read that does not exist.
    Tests {
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
    },
}

fn main() {
    if let Err(e) = run() {
        eprintln!("curupira-sites: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    match Cli::parse().cmd {
        Cmd::EmitDriver => {
            print!("{DRIVER_JS}");
            Ok(())
        }
        Cmd::Shape { cmd, pretty } => {
            let mut raw = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw)?;
            let shaped = curupira_sites::structure(&cmd, &raw);
            println!("{}", if pretty {
                serde_json::to_string_pretty(&shaped)?
            } else {
                serde_json::to_string(&shaped)?
            });
            Ok(())
        }
        Cmd::Prefer { cmd } => {
            println!("{}", curupira_sites::prefer_structured(&cmd.join(" ")));
            Ok(())
        }
        Cmd::EmitSupervisor => {
            print!("{}", curupira_sites::terminal::SUPERVISOR_JS);
            Ok(())
        }
        Cmd::EmitSurvey { quiet_ms, timeout_ms } => {
            print!("{}", curupira_sites::mapper::emit_survey_when_settled(quiet_ms, timeout_ms));
            Ok(())
        }
        Cmd::Draft { id, base_url } => {
            let mut buf = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf)?;
            let surveys: Vec<curupira_sites::mapper::PageSurvey> = serde_json::from_str(&buf)?;

            // Surveys taken while the page was still moving are called out
            // rather than folded in silently — an incomplete map that looks
            // complete is how a profile ends up missing half a console.
            // An interstitial has no page surface, so folding it in produces a
            // profile page that looks real and reads nothing. Refuse rather than
            // warn: this is the failure that silently invalidated three rounds.
            let waiting: Vec<&str> =
                surveys.iter().filter(|s| s.interstitial).map(|s| s.url.as_str()).collect();
            if !waiting.is_empty() {
                return Err(format!(
                    "{} survey(s) captured an INTERSTITIAL, not a page (auth handshake or \
                     spinner): {}. Surveying an unauthenticated tab yields a map of nothing that \
                     looks like a map of something — re-survey through an authenticated session.",
                    waiting.len(),
                    waiting.join(", ")
                )
                .into());
            }

            let unsettled: Vec<&str> = surveys
                .iter()
                .filter(|s| !s.settled)
                .map(|s| s.url.as_str())
                .collect();
            if !unsettled.is_empty() {
                eprintln!(
                    "warning: {} survey(s) never went quiet, so this draft may be incomplete: {}",
                    unsettled.len(),
                    unsettled.join(", ")
                );
            }

            let draft = curupira_sites::mapper::draft_profile(&id, &base_url, &surveys)?;
            println!("{}", serde_yaml::to_string(&draft)?);
            eprintln!(
                "drafted {} page(s); every control is `mutate` until you classify it, and `match` \
                 is empty so this profile claims no tab yet",
                draft.pages.len()
            );
            Ok(())
        }
        Cmd::Curate { dir, id, match_urls } => {
            let profiles = browser_only(load_all(&[dir])?, "curate");
            let [draft] = &profiles[..] else {
                return Err(format!(
                    "curate takes exactly one draft profile; found {}",
                    profiles.len()
                )
                .into());
            };
            let dropped: usize = draft.pages.iter().map(|p| p.actions.len()).sum();
            let ro = curupira_sites::mapper::read_only(draft, &id, match_urls);
            ro.validate()?;
            println!("{}", serde_yaml::to_string(&ro)?);
            eprintln!(
                "curated '{}' -> '{}': {} page(s) kept, {} unreviewed control(s) dropped. \
                 Read-only by construction; the draft keeps them for review.",
                draft.id, id, ro.pages.len(), dropped
            );
            Ok(())
        }
        Cmd::Skill { dirs, out } => {
            for pr in &browser_only(load_all(&dirs)?, "skill") {
                let md = curupira_sites::skill::render(pr)?;
                match &out {
                    None => println!("{md}"),
                    Some(dir) => {
                        let d = dir.join(format!("site-{}", pr.id));
                        std::fs::create_dir_all(&d)?;
                        std::fs::write(d.join("SKILL.md"), &md)?;
                        eprintln!("wrote {}/SKILL.md", d.display());
                    }
                }
            }
            Ok(())
        }
        Cmd::Check { dirs } => {
            let profiles = load_all(&dirs)?;
            let b = Bundle::compile(&profiles)?;
            let tools: usize = b.sites.iter().map(|s| s.tools.len()).sum();

            // Lints are a GATE here and a warning in `build`. A linted profile
            // loads and runs — it just quietly does the wrong thing — so the
            // place to stop it is the check a human or CI runs deliberately,
            // not the compile step someone runs to get unblocked.
            let mut linted = 0usize;
            let mut refused = 0usize;
            for pr in &profiles {
                for r in pr.refused() {
                    eprintln!("refused [{}]: {r}", pr.id());
                    refused += 1;
                }
                for l in pr.lints() {
                    eprintln!("lint [{}]: {l}", pr.id());
                    linted += 1;
                }
            }
            if refused > 0 || linted > 0 {
                return Err(format!("{refused} refused read(s), {linted} lint(s) — see above").into());
            }
            println!("ok: {} site(s), {} tool(s)", b.sites.len(), tools);
            Ok(())
        }
        Cmd::List { dirs } => {
            let b = Bundle::compile(&load_all(&dirs)?)?;
            for s in &b.sites {
                match &s.target {
                    SiteTarget::Browser { base_url, match_urls, .. } => {
                        println!("{}  ({})", s.id, base_url);
                        println!("  match: {}", if match_urls.is_empty() {
                            "<none — never auto-selected>".to_string()
                        } else {
                            match_urls.join(", ")
                        });
                    }
                    SiteTarget::MacosApp { bundle_id, .. } => {
                        println!("{}  (macos-app {bundle_id})", s.id);
                    }
                    SiteTarget::Desktop { app, tier, .. } => {
                        println!("{}  (desktop {app}, tier {})", s.id, tier.as_str());
                    }
                }
                for t in &s.tools {
                    // Mutating tools are marked in the listing because this is
                    // the review surface: what could change the host if granted.
                    let mark = match t.effect {
                        Some(curupira_sites::Effect::Mutate) => " [MUTATES]",
                        _ => "",
                    };
                    println!("    {}{mark}", t.name);
                }
            }
            Ok(())
        }
        Cmd::Tests { dirs } => {
            let b = Bundle::compile(&load_all(&dirs)?)?;
            let mut total = 0usize;
            for s in &b.sites {
                let tests = match &s.target {
                    SiteTarget::Browser { tests, .. } => tests,
                    SiteTarget::MacosApp { tests, .. } => {
                        if !tests.is_empty() {
                            println!("{}  ({} case(s), macos-app)", s.id, tests.len());
                        }
                        for t in tests {
                            total += 1;
                            let mut want = vec![format!("{} ready signal(s)", t.ready.len())];
                            if !t.expect_controls.is_empty() {
                                want.push(format!("{} control(s)", t.expect_controls.len()));
                            }
                            if !t.read_checks.is_empty() {
                                want.push(format!("{} read(s)", t.read_checks.len()));
                            }
                            println!("    {}  @ view {}  [{}]", t.name, t.view, want.join(", "));
                        }
                        continue;
                    }
                    SiteTarget::Desktop { .. } => continue,
                };
                if tests.is_empty() {
                    continue;
                }
                println!("{}  ({} case(s))", s.id, tests.len());
                for t in tests {
                    total += 1;
                    let mut want = Vec::new();
                    if !t.expect_controls.is_empty() {
                        want.push(format!("{} control(s)", t.expect_controls.len()));
                    }
                    if !t.expect_routes.is_empty() {
                        want.push(format!("{} route(s)", t.expect_routes.len()));
                    }
                    if !t.read_checks.is_empty() {
                        want.push(format!("{} read(s)", t.read_checks.len()));
                    }
                    if t.must_settle {
                        want.push("settle".to_string());
                    }
                    println!("    {}  @ {}  [{}]", t.name, t.route, want.join(", "));
                }
            }
            println!("{total} case(s) across {} site(s)", b.sites.iter().filter(|s| s.test_count() > 0).count());
            Ok(())
        }
        Cmd::Build { dirs, out, pretty } => {
            let profiles = load_all(&dirs)?;
            for pr in &profiles {
                for r in pr.refused() {
                    eprintln!("refused [{}]: {r}; its siblings compile", pr.id());
                }
                for l in pr.lints() {
                    eprintln!("warning [{}]: {l}", pr.id());
                }
            }
            let b = Bundle::compile(&profiles)?;
            let json = if pretty {
                serde_json::to_string_pretty(&b)?
            } else {
                serde_json::to_string(&b)?
            };
            if out == "-" {
                println!("{json}");
            } else {
                std::fs::write(&out, json)?;
                let tools: usize = b.sites.iter().map(|s| s.tools.len()).sum();
                let mutating: usize = b
                    .sites
                    .iter()
                    .flat_map(|s| &s.tools)
                    .filter(|t| t.effect == Some(curupira_sites::Effect::Mutate))
                    .count();
                eprintln!(
                    "wrote {out}: {} site(s), {tools} tool(s), {mutating} mutating",
                    b.sites.len()
                );
            }
            Ok(())
        }
    }
}

/// Load every profile under the given directories.
///
/// A directory containing no profiles is an **error**, not an empty result: the
/// overwhelmingly likely cause is a wrong path, and silently compiling an empty
/// bundle would leave the server with no site tools and nothing saying why.
fn browser_only(profiles: Vec<Profile>, verb: &str) -> Vec<ConsoleProfile> {
    profiles
        .into_iter()
        .filter_map(|p| match p {
            Profile::Browser(p) => Some(p),
            other => {
                eprintln!("{verb}: skipping '{}': {verb} renders browser profiles only", other.id());
                None
            }
        })
        .collect()
}

fn load_all(dirs: &[PathBuf]) -> Result<Vec<Profile>, Box<dyn std::error::Error>> {
    let mut out = Vec::new();
    for d in dirs {
        let before = out.len();
        collect(d, &mut out)?;
        if out.len() == before {
            return Err(format!(
                "no *.yaml or *.yml profiles found under {} — check the path",
                d.display()
            )
            .into());
        }
    }
    Ok(out)
}

fn collect(dir: &Path, out: &mut Vec<Profile>) -> Result<(), Box<dyn std::error::Error>> {
    if !dir.is_dir() {
        return Err(format!("not a directory: {}", dir.display()).into());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    // Sorted so a bundle is byte-stable across machines: readdir order is not
    // guaranteed, and an unstable bundle would show spurious diffs on every
    // rebuild and defeat review.
    entries.sort_by_key(std::fs::DirEntry::path);
    for e in entries {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or_default();
        if ext != "yaml" && ext != "yml" {
            continue;
        }
        let text = std::fs::read_to_string(&p)?;
        let profile = Profile::from_yaml(&text)
            .map_err(|err| format!("{}: {err}", p.display()))?;
        out.push(profile);
    }
    Ok(())
}
