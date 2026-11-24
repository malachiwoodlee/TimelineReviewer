//! M1a acceptance tests: the heavy lock, clean-heavy refusals, --force, fixture ownership,
//! check-registry, and the heavy-lock rule for scripts/.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const XTASK: &str = env!("CARGO_BIN_EXE_xtask");

struct Env {
    root: PathBuf,
    cache: PathBuf,
    target: PathBuf,
    wt: PathBuf,
}

impl Env {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("tlr-xtask-it-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let e = Env {
            cache: root.join("cache"),
            target: root.join("target"),
            wt: root.join("wt"),
            root,
        };
        for d in [
            &e.cache,
            &e.target,
            &e.wt,
            &e.target.join("release"),
            &e.target.join("release/incremental"),
            &e.target.join("debug/incremental"),
        ] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(e.target.join("release/big.bin"), b"x").unwrap();
        e
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(XTASK);
        c.args(args)
            .env("TLR_DEV_CACHE_TEST", "1")
            .env("TLR_DEV_CACHE", &self.cache)
            .env("CARGO_TARGET_DIR", &self.target)
            .env("TLR_WORKTREES", &self.wt);
        c
    }

    fn lock_path(&self) -> PathBuf {
        self.cache.join("heavy.lock")
    }

    fn lock_is_free(&self) -> bool {
        let f = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.lock_path())
            .unwrap();
        f.try_lock().is_ok()
    }

    fn wait_until_locked(&self) {
        let t = Instant::now();
        while self.lock_is_free() {
            assert!(t.elapsed() < Duration::from_secs(10), "lock never taken");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// A stand-in process named `name` (a script) running with its cwd in the worktree.
    fn standin(&self, name: &str) -> Child {
        let script = self.wt.join(name);
        fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        Command::new("chmod")
            .args(["+x"])
            .arg(&script)
            .status()
            .unwrap();
        Command::new(&script)
            .current_dir(&self.wt)
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn reap(mut c: Child) {
    let _ = c.kill();
    let _ = c.wait();
}

#[test]
fn heavy_holds_the_lock_for_the_command_and_releases_on_exit() {
    let e = Env::new("heavy");
    let mut h = e.cmd(&["heavy", "--", "sleep", "2"]).spawn().unwrap();
    e.wait_until_locked();
    assert!(!e.lock_is_free());
    assert!(h.wait().unwrap().success());
    assert!(e.lock_is_free());
}

#[test]
fn heavy_passes_through_the_exit_code() {
    let e = Env::new("exit");
    let st = e
        .cmd(&["heavy", "--", "sh", "-c", "exit 3"])
        .status()
        .unwrap();
    assert_eq!(st.code(), Some(3));
    assert!(e.lock_is_free());
}

#[test]
fn ctrl_c_releases_the_lock() {
    use std::os::unix::process::CommandExt;
    let e = Env::new("sigint");
    let mut h = e
        .cmd(&["heavy", "--", "sleep", "30"])
        .process_group(0)
        .spawn()
        .unwrap();
    e.wait_until_locked();
    // The lock is taken before the child is spawned; a SIGINT in that gap reaches a child that
    // does not exist yet. Wait for the child, then give it a moment to exec.
    let t = Instant::now();
    while !Command::new("pgrep")
        .args(["-P", &h.id().to_string()])
        .stdout(Stdio::null())
        .status()
        .unwrap()
        .success()
    {
        assert!(t.elapsed() < Duration::from_secs(10), "child never started");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    let pgid = i32::try_from(h.id()).unwrap();
    // Ctrl-C delivers SIGINT to the whole foreground process group.
    // SAFETY: plain kill(2) to the group we created.
    assert_eq!(unsafe { libc::kill(-pgid, libc::SIGINT) }, 0);
    let status = h.wait().unwrap();
    assert!(!status.success());
    assert!(e.lock_is_free(), "lock still held after Ctrl-C");
}

#[test]
fn clean_heavy_refuses_while_the_lock_is_held_and_names_the_holder() {
    let e = Env::new("held");
    let mut h = e.cmd(&["heavy", "--", "sleep", "20"]).spawn().unwrap();
    e.wait_until_locked();
    let out = e.cmd(&["clean-heavy"]).output().unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(
        t.contains(&format!("pid {}", h.id())),
        "holder not named: {t}"
    );
    assert!(t.contains("sleep 20"), "{t}");
    assert!(
        e.target.join("release/big.bin").exists(),
        "deleted despite the lock"
    );
    let _ = h.kill();
    let _ = h.wait();
}

#[test]
fn clean_heavy_refuses_with_a_cargo_or_bench_process_in_the_worktree() {
    for name in ["cargo", "timeline-reviewer-bench"] {
        let e = Env::new(name);
        let child = e.standin(name);
        std::thread::sleep(Duration::from_millis(300));
        let out = e.cmd(&["clean-heavy"]).output().unwrap();
        let t = text(&out);
        assert!(!out.status.success(), "{name}: {t}");
        assert!(
            t.contains(&child.id().to_string()),
            "{name}: pid not listed: {t}"
        );
        assert!(
            e.target.join("release/big.bin").exists(),
            "{name}: deleted anyway"
        );
        reap(child);
    }
}

#[test]
fn clean_heavy_with_nested_release_incremental_succeeds_and_counts_once() {
    let e = Env::new("nested");
    assert!(e.target.join("release/incremental").is_dir());
    let out = e.cmd(&["clean-heavy"]).output().unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(!t.contains("could not remove"), "{t}");
    assert_eq!(t.matches("will delete").count(), 2, "{t}");
    assert!(
        !t.contains("release/incremental"),
        "nested path planned: {t}"
    );
    assert!(!e.target.join("release").exists());
}

#[test]
fn disk_check_warns_when_the_target_dir_is_over_the_limit() {
    let e = Env::new("diskwarn");
    fs::write(e.target.join("release/big.bin"), vec![1u8; 64 * 1024]).unwrap();
    let warned = e
        .cmd(&["disk-check", "--need", "0"])
        .env("TLR_TARGET_WARN_GB", "0.00001")
        .output()
        .unwrap();
    let t = text(&warned);
    assert!(warned.status.success(), "{t}");
    assert!(t.contains("WARN"), "{t}");
    let quiet = e.cmd(&["disk-check", "--need", "0"]).output().unwrap();
    assert!(!text(&quiet).contains("WARN"), "{}", text(&quiet));
}

#[test]
fn clean_heavy_deletes_stale_deps_files_and_keeps_fresh_ones() {
    let e = Env::new("staledeps");
    let deps = e.target.join("debug/deps");
    fs::create_dir_all(&deps).unwrap();
    let old = deps.join("libold-1.rlib");
    let fresh = deps.join("libfresh-2.rlib");
    fs::write(&old, b"x").unwrap();
    fs::write(&fresh, b"x").unwrap();
    let ten_days = Duration::from_secs(10 * 86_400);
    File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - ten_days)
        .unwrap();
    let out = e.cmd(&["clean-heavy"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(!old.exists(), "{}", text(&out));
    assert!(fresh.exists(), "{}", text(&out));
}

#[test]
fn a_nested_heavy_does_not_deadlock_and_a_stale_marker_is_ignored() {
    let e = Env::new("nestedheavy");
    let mut child = e
        .cmd(&["heavy", "--", XTASK, "heavy", "--", "true"])
        .spawn()
        .unwrap();
    let t = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if t.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            panic!("nested heavy deadlocked");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success());
    assert!(e.lock_is_free());

    // A marker naming a dead pid grants nothing: a real holder still blocks the second heavy.
    let mut dead = Command::new("true").spawn().unwrap();
    dead.wait().unwrap();
    let mut holder = e.cmd(&["heavy", "--", "sleep", "3"]).spawn().unwrap();
    e.wait_until_locked();
    let t = Instant::now();
    let st = e
        .cmd(&["heavy", "--", "true"])
        .env("TLR_HEAVY_LOCK_HELD", dead.id().to_string())
        .status()
        .unwrap();
    assert!(st.success());
    assert!(
        t.elapsed() >= Duration::from_secs(1),
        "stale marker skipped the lock"
    );
    let _ = holder.wait();
}

#[test]
fn clean_heavy_ignores_unrelated_processes() {
    let e = Env::new("unrelated");
    let child = e.standin("somethingelse");
    std::thread::sleep(Duration::from_millis(300));
    let out = e.cmd(&["clean-heavy"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(!e.target.join("release").exists());
    reap(child);
}

#[test]
fn force_lists_then_deletes() {
    let e = Env::new("force");
    let child = e.standin("cargo");
    std::thread::sleep(Duration::from_millis(300));
    let out = e.cmd(&["clean-heavy", "--force"]).output().unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(
        t.contains(&child.id().to_string()),
        "processes not listed: {t}"
    );
    let will = t.find("will delete").expect("no plan printed");
    let removed = t.find("removed ").expect("nothing removed");
    assert!(will < removed, "plan must print before deleting: {t}");
    assert!(!e.target.join("release").exists());
    assert!(!e.target.join("debug/incremental").exists());
    reap(child);
}

#[test]
fn without_force_only_fixtures_of_exited_owners_go() {
    let e = Env::new("fixtures");
    let live = Command::new("sleep").arg("30").spawn().unwrap();
    let mut dead = Command::new("true").spawn().unwrap();
    dead.wait().unwrap();
    let fx = e.cache.join("fixtures");
    let live_dir = fx.join(format!("wt-{}", live.id()));
    let dead_dir = fx.join(format!("wt-{}", dead.id()));
    let unowned = fx.join("handmade");
    for d in [&live_dir, &dead_dir, &unowned] {
        fs::create_dir_all(d).unwrap();
        File::create(d.join("f.csv")).unwrap();
    }
    let out = e.cmd(&["clean-heavy"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(!dead_dir.exists(), "exited owner's fixtures must go");
    assert!(live_dir.exists(), "running owner's fixtures must stay");
    assert!(unowned.exists(), "fixtures with no owner pid must stay");
    let forced = e.cmd(&["clean-heavy", "--force"]).output().unwrap();
    assert!(forced.status.success());
    assert!(!live_dir.exists());
    reap(live);
}

fn write_tree(dir: &Path, npmrc: &str) {
    fs::create_dir_all(dir.join("ui")).unwrap();
    fs::write(dir.join(".npmrc"), npmrc).unwrap();
    fs::write(dir.join("package.json"), "{}").unwrap();
    fs::write(dir.join("ui/package.json"), "{}").unwrap();
    fs::write(dir.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
}

const PRIVATE: &str = "https://registry.example.test/npm/";
const PRIVATE_NPMRC: &str = "registry=https://registry.example.test/npm/\n//registry.example.test/npm/:_authToken=${NPM_TOKEN}\n";

fn registry_cmd(root: Option<&Path>, required: Option<&str>) -> Command {
    let mut c = Command::new(XTASK);
    c.arg("check-registry");
    if let Some(r) = root {
        c.arg("--root").arg(r);
    }
    match required {
        Some(v) => c.env("TLR_REQUIRED_REGISTRY", v),
        None => c.env_remove("TLR_REQUIRED_REGISTRY"),
    };
    c
}

#[test]
fn check_registry_passes_the_repository_tree() {
    let out = registry_cmd(None, None).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn check_registry_defaults_to_the_public_registry() {
    let e = Env::new("registry-public");
    let ok = e.root.join("ok");
    write_tree(&ok, "registry=https://registry.npmjs.org/\n");
    let out = registry_cmd(Some(&ok), None).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));

    let none = e.root.join("none");
    write_tree(&none, "");
    fs::remove_file(none.join(".npmrc")).unwrap();
    let out = registry_cmd(Some(&none), None).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));

    let other = e.root.join("other");
    write_tree(&other, "registry=https://registry.example.test/npm/\n");
    let out = registry_cmd(Some(&other), None).output().unwrap();
    assert!(!out.status.success());
    assert!(text(&out).contains("registry must be"), "{}", text(&out));
}

#[test]
fn check_registry_with_a_required_registry_fails_a_copy_that_names_the_public_one() {
    let e = Env::new("registry");
    let good = e.root.join("good");
    write_tree(&good, PRIVATE_NPMRC);
    let ok = registry_cmd(Some(&good), Some(PRIVATE)).output().unwrap();
    assert!(ok.status.success(), "{}", text(&ok));

    let bad = e.root.join("bad");
    write_tree(&bad, "registry=https://registry.npmjs.org/\n");
    let out = registry_cmd(Some(&bad), Some(PRIVATE)).output().unwrap();
    assert!(!out.status.success());
    assert!(text(&out).contains("registry.npmjs.org"), "{}", text(&out));

    let lock = e.root.join("lock");
    write_tree(&lock, PRIVATE_NPMRC);
    fs::write(
        lock.join("pnpm-lock.yaml"),
        "tarball: https://registry.npmjs.org/x.tgz\n",
    )
    .unwrap();
    let out = registry_cmd(Some(&lock), Some(PRIVATE)).output().unwrap();
    assert!(!out.status.success());

    let token = e.root.join("token");
    write_tree(
        &token,
        &format!("{PRIVATE_NPMRC}//registry.example.test/:_authToken=abc123\n"),
    );
    let out = registry_cmd(Some(&token), Some(PRIVATE)).output().unwrap();
    assert!(!out.status.success());
    assert!(text(&out).contains("literal auth token"));
}

// ---- the heavy-lock rule for scripts/: a small shell lexer, not a line grep -------------------
//
// A line grep misses `docker` reached through a variable or array, a quoted "docker", and a
// command chained after `&&` or `||`; it also flags the second line of a `\` continuation, and a
// `HEAVY` or `xtask heavy --` inside a comment or string counted as a guard. The lexer below
// splits a script into commands the way the shell does (continuations joined, quotes and comments
// honored, `;` `&&` `||` `|` `$(` `(` and newlines as separators, here-docs skipped), then judges
// the first word of each command.

/// One command: its words, dequoted. `$VAR` references stay as written.
type Cmd = Vec<String>;

/// Prefix of the pseudo-word that carries a here-doc body on the command it feeds.
const HEREDOC: &str = "\u{0}heredoc:";

#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Dq,
    /// `$(`: the char index where the inner text starts.
    Sub(usize),
    /// A backtick pair: the char index where the inner text starts.
    Tick(usize),
    /// A plain `( ... )` subshell.
    Paren,
}

/// Splits a shell script into commands. A command substitution stays in its word as
/// `$(inner text)`, so `$(echo docker) run` still names docker; its inner commands are also
/// returned as commands of their own. A here-doc body rides on the command it feeds, as a word
/// starting with `HEREDOC`. Not a full parser: no aliases, no `eval` (a documented limit).
fn lex_commands(src: &str) -> Vec<Cmd> {
    let chars: Vec<char> = src.chars().collect();
    let mut out: Vec<Cmd> = Vec::new();
    // One (words, current word) pair per open `$(`/`(`, so a `)` resumes the outer command.
    let mut cmds: Vec<(Cmd, String, bool)> = vec![(Vec::new(), String::new(), false)];
    let mut frames: Vec<Frame> = Vec::new();
    let mut in_single = false;
    let mut array_depth = 0usize; // inside `NAME=( ... )`: newlines and `;` are plain spacing
    let mut heredocs: Vec<(String, bool)> = Vec::new();
    let mut i = 0;

    fn end_word(cmds: &mut [(Cmd, String, bool)]) {
        let top = cmds.last_mut().unwrap();
        if top.2 || !top.1.is_empty() {
            let w = std::mem::take(&mut top.1);
            top.0.push(w);
        }
        top.2 = false;
    }
    fn end_cmd(cmds: &mut [(Cmd, String, bool)], out: &mut Vec<Cmd>) {
        end_word(cmds);
        let words = std::mem::take(&mut cmds.last_mut().unwrap().0);
        if !words.is_empty() {
            out.push(words);
        }
    }

    while i < chars.len() {
        let c = chars[i];
        let in_dq = frames.last() == Some(&Frame::Dq);
        // Closes the innermost `$(` or backtick: its inner text joins the outer word.
        let close_sub =
            |frames: &mut Vec<Frame>, cmds: &mut Vec<(Cmd, String, bool)>, at: usize| {
                let start = match frames.pop() {
                    Some(Frame::Sub(s)) | Some(Frame::Tick(s)) => s,
                    _ => return,
                };
                if cmds.len() > 1 {
                    cmds.pop();
                }
                let inner: String = chars[start..at.max(start)].iter().collect();
                let top = cmds.last_mut().unwrap();
                top.1.push_str(&format!("$({inner})"));
                top.2 = true;
            };
        let next = chars.get(i + 1).copied();
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                cmds.last_mut().unwrap().1.push(c);
            }
            i += 1;
            continue;
        }
        if c == '\\' {
            match next {
                Some('\n') => i += 2, // continuation: the two characters vanish
                Some(n) => {
                    let top = cmds.last_mut().unwrap();
                    top.1.push(n);
                    top.2 = true;
                    i += 2;
                }
                None => i += 1,
            }
            continue;
        }
        if in_dq {
            match c {
                '"' => {
                    frames.pop();
                }
                '$' if next == Some('(') => {
                    frames.push(Frame::Sub(i + 2));
                    cmds.push((Vec::new(), String::new(), false));
                    i += 1;
                }
                _ => cmds.last_mut().unwrap().1.push(c),
            }
            i += 1;
            continue;
        }
        match c {
            '\'' => {
                in_single = true;
                cmds.last_mut().unwrap().2 = true;
            }
            '"' => {
                frames.push(Frame::Dq);
                cmds.last_mut().unwrap().2 = true;
            }
            '#' if cmds.last().unwrap().1.is_empty() && !cmds.last().unwrap().2 => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '<' if next == Some('<') && chars.get(i + 2) != Some(&'<') => {
                // Here-doc: remember the delimiter, skip the body at the next newline.
                let mut j = i + 2;
                let strip_tabs = chars.get(j) == Some(&'-');
                if strip_tabs {
                    j += 1;
                }
                while chars.get(j).is_some_and(|c| *c == ' ' || *c == '\t') {
                    j += 1;
                }
                let mut delim = String::new();
                while let Some(&d) = chars.get(j) {
                    if d.is_whitespace() || ";|&()<>".contains(d) {
                        break;
                    }
                    if d != '\'' && d != '"' && d != '\\' {
                        delim.push(d);
                    }
                    j += 1;
                }
                heredocs.push((delim, strip_tabs));
                end_word(&mut cmds);
                i = j;
                continue;
            }
            '\n' => {
                end_word(&mut cmds);
                i += 1;
                for (delim, strip_tabs) in std::mem::take(&mut heredocs) {
                    // Consume lines up to the one that is exactly the delimiter; the body rides
                    // on the command the here-doc feeds.
                    let mut body = String::new();
                    while i < chars.len() {
                        let end = chars[i..]
                            .iter()
                            .position(|c| *c == '\n')
                            .map_or(chars.len(), |p| i + p);
                        let line: String = chars[i..end].iter().collect();
                        i = (end + 1).min(chars.len());
                        let check = if strip_tabs {
                            line.trim_start_matches('\t')
                        } else {
                            line.as_str()
                        };
                        if check == delim {
                            break;
                        }
                        body.push_str(&line);
                        body.push('\n');
                    }
                    cmds.last_mut().unwrap().0.push(format!("{HEREDOC}{body}"));
                }
                if array_depth == 0 {
                    end_cmd(&mut cmds, &mut out);
                }
                continue;
            }
            ' ' | '\t' => end_word(&mut cmds),
            '(' if cmds.last().unwrap().1.ends_with('=') || array_depth > 0 => {
                // `NAME=(` opens an array literal; its words belong to the assignment.
                array_depth += 1;
                cmds.last_mut().unwrap().1.push('(');
                end_word(&mut cmds);
            }
            ')' if array_depth > 0 => {
                array_depth -= 1;
                end_word(&mut cmds);
            }
            '$' if next == Some('(') => {
                frames.push(Frame::Sub(i + 2));
                cmds.push((Vec::new(), String::new(), false));
                i += 1;
            }
            '`' => {
                end_cmd(&mut cmds, &mut out);
                if matches!(frames.last(), Some(Frame::Tick(_))) {
                    close_sub(&mut frames, &mut cmds, i);
                } else {
                    frames.push(Frame::Tick(i + 1));
                    cmds.push((Vec::new(), String::new(), false));
                }
            }
            '(' | ';' | '&' | '|' => {
                if array_depth > 0 {
                    end_word(&mut cmds);
                } else {
                    end_cmd(&mut cmds, &mut out);
                }
                if c == '(' {
                    frames.push(Frame::Paren);
                }
            }
            ')' => {
                end_cmd(&mut cmds, &mut out);
                if matches!(frames.last(), Some(Frame::Paren)) {
                    frames.pop();
                } else {
                    close_sub(&mut frames, &mut cmds, i);
                }
            }
            _ => cmds.last_mut().unwrap().1.push(c),
        }
        i += 1;
    }
    while !cmds.is_empty() {
        end_cmd(&mut cmds, &mut out);
        cmds.pop();
        if cmds.is_empty() {
            break;
        }
    }
    out
}

/// Tokens of `s` split on anything that is not part of a program name.
fn name_tokens(s: &str) -> impl Iterator<Item = &str> {
    // A leading `-` is an option or a `${X:-default}` separator, never part of the name.
    s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'))
        .map(|t| t.trim_start_matches('-'))
        .filter(|t| !t.is_empty())
}

/// True when a word names docker or qemu-system outside any command substitution, or inside one
/// that only resolves a name (`$(echo docker)`, `$(command -v docker)`, `$(which docker)`).
/// A substitution that runs something else (`$(docker info ...)`) yields output, not a program.
fn names_heavy_program(word: &str) -> bool {
    let mut kept = String::new();
    let mut rest = word;
    while let Some(at) = rest.find("$(") {
        kept.push_str(&rest[..at]);
        let body = &rest[at + 2..];
        let mut depth = 1usize;
        let mut end = body.len();
        for (k, c) in body.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = k;
                        break;
                    }
                }
                _ => {}
            }
        }
        let inner = &body[..end];
        let resolves = [
            "echo ",
            "printf ",
            "command ",
            "which ",
            "type ",
            "basename ",
        ]
        .iter()
        .any(|v| inner.trim_start().starts_with(v));
        if resolves {
            kept.push(' ');
            kept.push_str(inner);
        }
        rest = body.get(end + 1..).unwrap_or("");
    }
    kept.push_str(rest);
    name_tokens(&kept).any(is_heavy_program)
}

fn is_heavy_program(s: &str) -> bool {
    let base = s.rsplit('/').next().unwrap_or(s);
    base == "docker" || base.starts_with("qemu-system")
}

/// The variable a word expands: `$D`, `${D}`, `${D}x`, `${ARR[@]}`. None for a plain word.
fn var_name(w: &str) -> Option<&str> {
    let rest = w.strip_prefix('$')?;
    let rest = rest.strip_prefix('{').unwrap_or(rest);
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

/// What the scan found in one script.
#[derive(Default)]
struct Scan {
    /// Heavy commands outside the lock, as the offending command text.
    violations: Vec<String>,
    /// Heavy commands that run under the lock (or are exempt read-only docker queries).
    guarded: usize,
}

fn scan_script(src: &str) -> Scan {
    let mut scan = Scan::default();
    let mut heavy_vars: Vec<String> = Vec::new();
    scan_into(src, &mut scan, &mut heavy_vars);
    scan
}

/// Options that take a value, per wrapper, so `nice -n 5 docker` peels `-n 5`.
fn wrapper_value_opts(wrapper: &str) -> &'static [&'static str] {
    match wrapper {
        "nice" => &["-n"],
        "caffeinate" => &["-t", "-w"],
        "sudo" => &["-u", "-g"],
        "xargs" => &["-n", "-I", "-P", "-L", "-s", "-E"],
        "timeout" => &["-s", "-k"],
        "env" => &["-u", "-S"],
        _ => &[],
    }
}

fn scan_into(src: &str, scan: &mut Scan, heavy_vars: &mut Vec<String>) {
    for cmd in lex_commands(src) {
        let text = cmd.join(" ");
        // Peel leading `NAME=value` assignments and wrappers that do not change what runs. An
        // assignment whose value (or array elements) names docker or qemu-system, or another heavy
        // variable, makes NAME heavy.
        let mut words: Vec<&str> = cmd.iter().map(String::as_str).collect();
        while let Some(&w) = words.first() {
            if matches!(
                w,
                "exec"
                    | "command"
                    | "time"
                    | "nohup"
                    | "!"
                    | "{"
                    | "if"
                    | "then"
                    | "else"
                    | "elif"
                    | "do"
                    | "while"
                    | "until"
            ) {
                words.remove(0);
                continue;
            }
            // Wrappers with options: drop the wrapper, its flags, and a flag's value.
            if matches!(
                w,
                "env"
                    | "sudo"
                    | "nice"
                    | "timeout"
                    | "caffeinate"
                    | "arch"
                    | "xargs"
                    | "export"
                    | "declare"
                    | "typeset"
                    | "local"
                    | "readonly"
            ) {
                words.remove(0);
                while let Some(&o) = words.first() {
                    if !o.starts_with('-') {
                        break;
                    }
                    words.remove(0);
                    if wrapper_value_opts(w).contains(&o) && !words.is_empty() {
                        words.remove(0);
                    }
                }
                // timeout takes a duration before the command: 600, 1.5, 10m.
                if w == "timeout"
                    && words.first().is_some_and(|d| {
                        d.starts_with(|c: char| c.is_ascii_digit())
                            && d.chars().all(|c| c.is_ascii_digit() || ".smhd".contains(c))
                    })
                {
                    words.remove(0);
                }
                continue;
            }
            let Some((name, value)) = w.split_once('=') else {
                break;
            };
            let name = name.trim_end_matches('+');
            let is_name = !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !is_name {
                break;
            }
            // `NAME=(` opens an array: every remaining word is an element of it.
            let taken = if value == "(" { words.len() } else { 1 };
            let heavy = words[..taken].iter().any(|v| {
                names_heavy_program(v)
                    || v.split('=')
                        .any(|p| var_name(p).is_some_and(|x| heavy_vars.iter().any(|h| h == x)))
            });
            if heavy {
                heavy_vars.push(name.to_string());
            }
            words.drain(..taken);
        }
        let Some(&w0) = words.first() else { continue };
        let at = |n: usize| words.get(n).copied().unwrap_or("");
        // The guard: only at the start of a command. `HEAVY` is release-linux.sh's helper, which
        // runs `cargo xtask heavy --`.
        let wrapped = w0 == "HEAVY"
            || (w0 == "cargo" && at(1) == "xtask" && at(2) == "heavy" && at(3) == "--")
            || (w0 == "xtask" && at(1) == "heavy" && at(2) == "--");
        // A command word that is an expansion (`$D`, `"${X:-docker}"`, `$(echo docker)`) names
        // docker when any piece of it does, or when it is a variable assigned that way.
        let program_heavy = is_heavy_program(w0)
            || (w0.starts_with('$') && names_heavy_program(w0))
            || var_name(w0).is_some_and(|v| heavy_vars.iter().any(|h| h == v));
        let cargo_heavy = w0 == "cargo" && matches!(at(1), "build" | "run" | "test" | "bench")
            || (matches!(w0, "cargo" | "pnpm" | "npx") && at(1) == "tauri" && at(2) == "build")
            || w0.ends_with("gen-fixtures");
        // Read-only docker queries take no real memory.
        let docker_query =
            w0 == "docker" && (at(1) == "info" || (at(1) == "image" && at(2) == "inspect"));
        if wrapped || docker_query {
            scan.guarded += 1;
        } else if program_heavy || cargo_heavy {
            scan.violations.push(text);
        } else if matches!(
            w0.rsplit('/').next().unwrap_or(w0),
            "sh" | "bash" | "zsh" | "dash"
        ) {
            // A shell runs a script of its own: the `-c` argument, or a here-doc on its stdin.
            // Judge that text as commands in its own right (outside the lock, so unwrapped).
            let c_arg = words.iter().position(|w| {
                w.starts_with('-')
                    && !w.starts_with("--")
                    && w[1..].chars().all(char::is_alphabetic)
                    && w.contains('c')
            });
            if let Some(script) = c_arg.and_then(|k| words.get(k + 1)) {
                scan_into(script, scan, heavy_vars);
            }
            for w in &words {
                if let Some(body) = w.strip_prefix(HEREDOC) {
                    scan_into(body, scan, heavy_vars);
                }
            }
        }
    }
}

fn violations_of(src: &str) -> Vec<String> {
    scan_script(src).violations
}

#[test]
fn every_heavy_step_in_scripts_runs_under_the_heavy_lock() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts");
    let mut checked = 0;
    for entry in fs::read_dir(&dir).unwrap().flatten() {
        // Top-level scripts only: scripts/linux/ holds files that run inside the build container
        // (build-inner.sh calls `cargo tauri build` there), where the Mac's heavy lock does not apply.
        if entry.path().is_dir() {
            continue;
        }
        let body = fs::read_to_string(entry.path()).unwrap();
        let scan = scan_script(&body);
        if let Some(v) = scan.violations.first() {
            panic!(
                "{}: heavy step outside the lock: {v}",
                entry.path().display()
            );
        }
        checked += scan.guarded;
    }
    assert!(
        checked >= 3,
        "expected the scripts to hold heavy steps, found {checked}"
    );
}

#[test]
fn heavy_rule_catches_each_way_around_the_lock() {
    // (name, script). Every one of these must be flagged.
    let bad: &[(&str, &str)] = &[
        ("bare docker run", "docker run --rm big-image make -j8"),
        (
            "bare qemu-system",
            "qemu-system-aarch64 -m 4096 -hda disk.qcow2",
        ),
        (
            "HEAVY in a trailing comment",
            "docker run --rm big-image make  # not HEAVY work, honest",
        ),
        (
            "HEAVY in a string",
            "echo \"HEAVY step next\"; docker run --rm big-image make",
        ),
        (
            "xtask heavy in a string",
            "echo 'cargo xtask heavy -- ok' && docker run x",
        ),
        (
            "argv array run directly",
            "RUN=(docker run --rm big-image make)\n\"${RUN[@]}\"",
        ),
        (
            "docker info && docker run",
            "docker info >/dev/null && docker run --rm big-image make",
        ),
        (
            "image inspect || docker build",
            "docker image inspect x >/dev/null || docker build -t x .",
        ),
        (
            "docker via a variable",
            "D=docker; $D run --rm big-image make",
        ),
        (
            "docker via a quoted variable",
            "D=docker\n\"$D\" run --rm big-image make",
        ),
        ("quoted docker", "\"docker\" run --rm big-image make"),
        ("single-quoted docker", "'docker' run --rm big-image make"),
        (
            "qemu via a variable",
            "Q=qemu-system-\n\"${Q}aarch64\" -m 4096",
        ),
        ("docker after a pipe", "echo x | docker run -i img cat"),
        (
            "docker in a command substitution",
            "x=$(docker run --rm img make)",
        ),
        (
            "docker in a quoted substitution",
            "x=\"$(docker run --rm img make)\"",
        ),
        ("docker behind exec", "exec docker run --rm img make"),
        (
            "docker after then",
            "if true; then docker run --rm img make; fi",
        ),
        ("cargo build", "cargo build --release"),
        ("tauri build", "pnpm tauri build --debug"),
        (
            "docker on a continuation line",
            "docker \\\n  run --rm big-image make",
        ),
        (
            "xtask heavy only after the command",
            "docker run --rm img make # cargo xtask heavy --",
        ),
        (
            "lock spelled in an argument",
            "echo cargo xtask heavy -- ; docker run x",
        ),
        // verifier round 5
        (
            "bash -c, double quotes",
            "bash -c \"docker run --rm big-image make\"",
        ),
        (
            "sh -c, single quotes",
            "sh -c 'docker run --rm big-image make'",
        ),
        ("bash -lc", "bash -lc 'cd x && docker run --rm img make'"),
        (
            "env FOO=1 docker run",
            "env FOO=1 docker run --rm big-image make",
        ),
        (
            "command docker run",
            "command docker run --rm big-image make",
        ),
        (
            "echo docker substitution as command",
            "$(echo docker) run --rm big-image make",
        ),
        (
            "backtick echo docker",
            "`echo docker` run --rm big-image make",
        ),
        (
            "here-doc into bash",
            "bash <<EOF\ndocker run --rm big-image make\nEOF",
        ),
        (
            "here-doc into sh with dash",
            "sh <<-'EOF'\n\tdocker run x\n\tEOF",
        ),
        (
            "variable from command -v",
            "D=$(command -v docker); \"$D\" run --rm big-image make",
        ),
        ("variable from backticks", "D=`which docker`\n\"$D\" run x"),
        (
            "export D=docker",
            "export D=docker; $D run --rm big-image make",
        ),
        (
            "declare D=docker",
            "declare D=docker; $D run --rm big-image make",
        ),
        ("local D=docker", "f() { local D=docker; \"$D\" run x; }"),
        ("readonly D=docker", "readonly D=docker\n$D run x"),
        (
            "default expansion",
            "\"${DOCKER:-docker}\" run --rm big-image make",
        ),
        (
            "variable from default expansion",
            "D=\"${DOCKER:-docker}\"\n\"$D\" run x",
        ),
        ("sudo docker run", "sudo docker run --rm big-image make"),
        ("sudo -u", "sudo -u root docker run --rm big-image make"),
        (
            "nice docker run",
            "nice -n 5 docker run --rm big-image make",
        ),
        (
            "timeout docker run",
            "timeout 600 docker run --rm big-image make",
        ),
        ("timeout -s", "timeout -s KILL 10m docker run x"),
        (
            "caffeinate docker run",
            "caffeinate -i docker run --rm big-image make",
        ),
        ("caffeinate -t", "caffeinate -t 600 docker run x"),
        ("arch -arm64", "arch -arm64 docker run --rm big-image make"),
        (
            "arch -x86_64 qemu",
            "arch -x86_64 qemu-system-x86_64 -m 4096",
        ),
        ("xargs docker", "echo x | xargs -n 1 docker run"),
        (
            "stacked wrappers",
            "sudo nice -n 5 caffeinate -i docker run x",
        ),
        (
            "qemu via command -v",
            "Q=$(command -v qemu-system-aarch64)\n\"$Q\" -m 4096",
        ),
        (
            "qemu substitution as command",
            "$(command -v qemu-system-aarch64) -m 4096",
        ),
        ("subshell", "(docker run --rm img make)"),
        ("sudo bash -c", "sudo bash -c 'docker run x'"),
    ];
    for (name, body) in bad {
        assert!(
            !violations_of(body).is_empty(),
            "not caught: {name}: {body:?}"
        );
    }
}

#[test]
fn heavy_rule_accepts_locked_and_read_only_steps() {
    let ok: &[(&str, &str)] = &[
        (
            "xtask heavy",
            "cargo xtask heavy -- docker run --rm big-image make",
        ),
        (
            "continuation after xtask heavy",
            "cargo xtask heavy -- \\\n  docker run --rm big-image make",
        ),
        ("HEAVY helper", "HEAVY docker build -t x ."),
        (
            "exec under the lock",
            "exec cargo xtask heavy -- env A=1 \"$SELF\" \"$@\"",
        ),
        (
            "array handed to the lock",
            "DK=(docker run -i img)\ncargo xtask heavy -- \"${DK[@]}\"",
        ),
        (
            "array handed to HEAVY",
            "RUN=(docker run img)\nHEAVY \"${RUN[@]}\"",
        ),
        (
            "tar piped into the lock",
            "TAR=(tar -cf -)\n\"${TAR[@]}\" | cargo xtask heavy -- docker run -i img",
        ),
        ("docker info", "docker info --format '{{.MemTotal}}'"),
        (
            "docker image inspect",
            "docker image inspect x --format '{{.Size}}'",
        ),
        (
            "substitution under the lock",
            "DPKG=\"$(cargo xtask heavy -- docker run --rm img cat x)\"",
        ),
        ("docker named in a string", "echo \"docker run is slow\""),
        ("docker named in a comment", "# docker run --rm img\ntrue"),
        (
            "here-doc body",
            "cat <<'EOF'\ndocker run --rm img\nEOF\ntrue",
        ),
        ("gen-fixtures through xtask", "cargo xtask gen-fixtures"),
        ("unrelated variable", "X=hello\n\"$X\" world"),
        (
            "bash -c under the lock",
            "cargo xtask heavy -- bash -c 'docker run x && docker rm y'",
        ),
        ("bash -c with no heavy step", "bash -c 'echo hi; ls'"),
        ("here-doc into cat", "cat <<EOF\ndocker run x\nEOF"),
        (
            "here-doc into bash with no heavy step",
            "bash <<EOF\necho hi\nEOF",
        ),
        ("sudo of an ordinary command", "sudo -u root ls /"),
        (
            "export of an ordinary value",
            "export PATH=/usr/bin:$PATH\nexport -n FOO",
        ),
        (
            "variable from a harmless substitution",
            "D=$(command -v git)\n\"$D\" status",
        ),
        (
            "substitution mentioning docker in a string",
            "x=\"$(echo 'run docker later' | wc -c)\"",
        ),
        ("timeout of an ordinary command", "timeout 5 ls"),
        (
            "arithmetic on a docker info result",
            "M=\"$(docker info --format x)\"\nn=$(( ${M:-0} / 1048576 ))\n\"${M:-0}\" 2>/dev/null || true",
        ),
        ("sudo xtask heavy", "sudo cargo xtask heavy -- docker run x"),
    ];
    for (name, body) in ok {
        assert!(
            violations_of(body).is_empty(),
            "false positive: {name}: {:?}",
            violations_of(body)
        );
    }
}
