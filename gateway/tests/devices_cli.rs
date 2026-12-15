//! `rd-mcp-devices` as a script uses it: the real binary against a store in a temp directory
//! (`--devices-db` / `--devices-key`, so `~/.config/rd-mcp` is never created), with the password
//! on stdin. Never a real password, never a remote target.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use rd_mcp::devices::{DeviceInput, Store};

const BIN: &str = env!("CARGO_BIN_EXE_rd-mcp-devices");
const PW: &str = "test-pw-1";

struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    fn new() -> Self {
        Scratch { dir: tempfile::tempdir().unwrap() }
    }
    fn db(&self) -> PathBuf {
        self.dir.path().join("store/devices.db")
    }
    fn key(&self) -> PathBuf {
        self.dir.path().join("keys/master.key")
    }
    fn store(&self) -> Store {
        Store::open(&self.db(), &self.key()).unwrap()
    }
    /// Run the binary with this scratch store's flags.
    fn run(&self, args: &[&str], stdin: Option<&str>) -> (i32, String, String) {
        let (db, key) = (self.db().display().to_string(), self.key().display().to_string());
        let mut cmd = Command::new(BIN);
        cmd.args(["--devices-db", &db, "--devices-key", &key]).args(args);
        match stdin {
            Some(text) => {
                cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
                let mut child = cmd.spawn().expect("spawn rd-mcp-devices");
                // Write, then close: the password is one line, and EOF follows.
                child.stdin.as_mut().unwrap().write_all(text.as_bytes()).expect("write stdin");
                drop(child.stdin.take());
                let out = child.wait_with_output().expect("wait rd-mcp-devices");
                (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
            }
            None => {
                cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
                let out = cmd.output().expect("run rd-mcp-devices");
                (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
            }
        }
    }
}

fn add(s: &Scratch, name: &str, id: &str, server: &str, key: Option<&str>, password: &str) -> (i32, String, String) {
    let mut args = vec!["add", "--name", name, "--target-id", id, "--server", server, "--password-stdin"];
    if let Some(k) = key {
        args.extend(["--key", k]);
    }
    s.run(&args, Some(password))
}

#[test]
fn add_list_remove_the_full_flow() {
    let s = Scratch::new();
    // Empty: nothing.
    assert_eq!(s.run(&["list"], None), (0, String::new(), String::new()));

    let (code, out, err) = add(&s, "office-pc", "123456789", "rd.example.com:21116", Some("k1"), &format!("{PW}\n"));
    assert_eq!((code, err.as_str()), (0, ""), "stdout: {out}");
    assert!(out.contains("added device 'office-pc'"), "{out}");
    assert!(!out.contains(PW), "the password is never printed: {out}");

    let (code, out, err) = add(&s, "home pc", "987654321", "home.example.net:21116", None, PW);
    assert_eq!((code, err.as_str()), (0, ""), "stdout: {out}");

    let (code, out, err) = s.run(&["list"], None);
    assert_eq!((code, err.as_str()), (0, ""));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines, ["home pc\t987654321\thome.example.net:21116", "office-pc\t123456789\trd.example.com:21116"], "by name, tab-separated, no key and no password");
    assert!(!out.contains(PW));

    // The CLI wrote through the encrypted store: the library reads the same password back.
    let store = s.store();
    let d = store.get("office-pc").unwrap();
    assert_eq!((d.target_id.as_str(), d.server.as_str(), d.key.as_str()), ("123456789", "rd.example.com:21116", "k1"));
    assert_eq!(store.password(&d).unwrap().as_str(), PW);
    // Nothing in the clear in the database file.
    let raw = std::fs::read(s.db()).unwrap();
    assert!(!raw.windows(PW.len()).any(|w| w == PW.as_bytes()));

    assert_eq!(s.run(&["remove", "--name", "office-pc"], None).0, 0);
    let (code, out, _) = s.run(&["list"], None);
    assert_eq!(code, 0);
    assert_eq!(out, "home pc\t987654321\thome.example.net:21116\n");
    assert!(s.store().get("office-pc").is_err());
}

#[test]
fn add_refuses_a_duplicate_name_and_bad_input() {
    let s = Scratch::new();
    assert_eq!(add(&s, "pc", "123456789", "rd.example.com:21116", None, PW).0, 0);
    let (code, stdout, err) = add(&s, "pc", "111222333", "other.example:21116", None, "test-pw-2");
    assert_ne!(code, 0);
    assert!(err.contains("already a device named 'pc'"), "{err}");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(!err.contains("test-pw-2"));
    // The first device is untouched.
    let d = s.store().get("pc").unwrap();
    assert_eq!(d.target_id, "123456789");
    assert_eq!(s.store().password(&d).unwrap().as_str(), PW);

    // The store's rules apply (usage errors are exit 2 from the argument parser).
    let (code, _, err) = add(&s, "pc2", "not an id", "rd.example.com:21116", None, PW);
    assert_eq!(code, 1);
    assert!(err.contains("target_id"), "{err}");
    let (code, _, err) = add(&s, "pc2", "111", "host:", None, PW);
    assert_eq!(code, 1);
    assert!(err.contains("server"), "{err}");
    let (code, _, err) = add(&s, "pc2", "111", "host:port", None, PW);
    assert_eq!(code, 1);
    assert!(err.contains("server"), "{err}");
    // An empty password line is refused.
    let (code, _, err) = add(&s, "pc2", "111", "rd.example.com:21116", None, "\n");
    assert_eq!(code, 1);
    assert!(err.contains("empty"), "{err}");
    // No password on stdin at all.
    let (code, _, err) = add(&s, "pc2", "111", "rd.example.com:21116", None, "");
    assert_eq!(code, 1);
    assert!(err.contains("no password"), "{err}");
    // Nothing was added by the failures.
    let (code, out, _) = s.run(&["list"], None);
    assert_eq!(code, 0);
    assert_eq!(out, "pc\t123456789\trd.example.com:21116\n");
    assert!(s.store().get("pc2").is_err());
}

#[test]
fn add_without_a_server_and_add_with_a_bare_host() {
    let s = Scratch::new();
    // No --server: the device uses RustDesk's public server.
    let (code, out, err) = s.run(&["add", "--name", "laptop", "--target-id", "555001234", "--password-stdin"], Some(PW));
    assert_eq!((code, err.as_str()), (0, ""), "stdout: {out}");
    assert!(out.contains("added device 'laptop'") && out.contains("public server"), "{out}");
    assert!(!out.contains(PW));
    // A host without a port is stored as host:21116.
    let (code, out, err) = s.run(&["add", "--name", "nas", "--target-id", "555001235", "--server", "nas.example.com", "--password-stdin"], Some("test-pw-2\n"));
    assert_eq!((code, err.as_str()), (0, ""), "stdout: {out}");
    assert!(out.contains("nas.example.com:21116"), "{out}");
    // The server column is empty for the public-server device (the line ends with two tabs).
    let (code, out, err) = s.run(&["list"], None);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, "laptop\t555001234\t\nnas\t555001235\tnas.example.com:21116\n");
    assert!(!out.contains(PW) && !out.contains("test-pw-2"));
    let store = s.store();
    let d = store.get("laptop").unwrap();
    assert_eq!(d.server, "");
    assert_eq!(store.password(&d).unwrap().as_str(), PW);
    assert_eq!(store.get("nas").unwrap().server, "nas.example.com:21116");
}

#[test]
fn remove_an_unknown_name_fails() {
    let s = Scratch::new();
    let (code, out, err) = s.run(&["remove", "--name", "nobody"], None);
    assert_ne!(code, 0);
    assert!(err.contains("no such device"), "{err}");
    assert!(out.is_empty());
    add(&s, "pc", "123456789", "rd.example.com:21116", None, PW);
    // An unknown name leaves the others alone, and the next `remove` still works.
    assert!(s.run(&["remove", "--name", "no body"], None).0 != 0);
    assert!(s.store().get("pc").is_ok());
    let (code, out, err) = s.run(&["remove", "--name", "pc"], None);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, "removed device 'pc'\n");
    assert!(s.store().get("pc").is_err());
}

#[test]
fn path_prints_both_files_and_flags_are_accepted_after_the_subcommand() {
    let s = Scratch::new();
    let (code, out, err) = s.run(&["path"], None);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, format!("db {}\nkey {}\n", s.db().display(), s.key().display()));

    let db = s.dir.path().join("other.db");
    let key = s.dir.path().join("other.key");
    let out = Command::new(BIN)
        .args(["path", "--devices-db"]).arg(&db).args(["--devices-key"]).arg(&key)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("db {}\nkey {}\n", db.display(), key.display()));
    // Neither file is created by `path` or by `list`.
    assert!(!db.exists() && !key.exists());
    let (code, out, _) = s.run(&["list"], None);
    assert_eq!((code, out.as_str()), (0, ""));
}

#[test]
fn a_store_that_cannot_be_opened_is_an_error_not_a_panic() {
    let s = Scratch::new();
    // A database with rows and no master key: the gateway refuses rather than make a new key.
    {
        let store = s.store();
        store.insert("pc", &DeviceInput { target_id: "123456789".into(), server: "rd.example.com:21116".into(), key: String::new() }, PW).unwrap();
    }
    std::fs::remove_file(s.key()).unwrap();
    let (code, out, err) = s.run(&["list"], None);
    assert_eq!(code, 1);
    assert!(out.is_empty());
    assert!(err.contains("master key file") && err.contains("missing"), "{err}");
    assert!(!s.key().exists(), "no new key over existing ciphertext");
    // A wrong key (32 bytes, but not the right ones).
    std::fs::write(s.key(), [7u8; 32]).unwrap();
    let (code, out, err) = s.run(&["list"], None);
    // Listing does not decrypt: it works, and shows no password.
    assert_eq!((code, out.as_str()), (0, "pc\t123456789\trd.example.com:21116\n"));
    assert!(err.is_empty());
    // A key file that is not a key.
    std::fs::write(s.key(), "not a key").unwrap();
    let (code, out, err) = s.run(&["list"], None);
    assert_eq!(code, 1);
    assert!(out.is_empty());
    assert!(err.contains("32 bytes"), "{err}");
    // A database file that is not a database.
    let junk = s.dir.path().join("junk.db");
    std::fs::write(&junk, "this is not sqlite").unwrap();
    let out = Command::new(BIN)
        .arg("--devices-db").arg(&junk)
        .args(["--devices-key"]).arg(s.key())
        .args(["list"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(&format!("device store {}", junk.display())), "{err}");
    assert!(out.stdout.is_empty());
    assert_eq!(std::fs::read(&junk).unwrap(), b"this is not sqlite", "the file is left as it was");
}

#[test]
fn the_password_flag_does_not_exist_and_there_is_no_password_in_help() {
    let s = Scratch::new();
    let (code, out, err) = s.run(&["add", "--name", "pc", "--target-id", "1", "--password", "never-on-argv"], None);
    assert_eq!(code, 2, "a clap usage error");
    assert!(err.contains("--password"), "clap says the argument is unexpected: {err}");
    assert!(!err.contains("never-on-argv"));
    assert!(out.is_empty(), "{out}");
    let (code, out, err) = s.run(&["--help"], None);
    assert_eq!(code, 0);
    assert!(err.is_empty(), "help goes to stdout: {err}");
    assert!(out.contains("--devices-db") && out.contains("--devices-key"), "{out}");
    assert!(out.contains("list") && out.contains("remove") && out.contains("path"), "{out}");
    assert!(!out.contains("--password"), "no password option at the top level: {out}");
    let (code, out2, err2) = s.run(&["add", "--help"], None);
    assert_eq!(code, 0);
    assert!(err2.is_empty(), "{err2}");
    assert!(out2.contains("--password-stdin"), "{out2}");
    assert!(!out2.contains("--password "), "{out2}");
}

#[test]
fn without_a_subcommand_and_without_a_terminal_it_refuses_to_draw() {
    let s = Scratch::new();
    // stdin and stdout are pipes in a test run: no terminal, so the TUI cannot start.
    let (code, out, err) = s.run(&[], None);
    assert_eq!(code, 1);
    assert!(out.is_empty(), "{out:?}");
    assert!(err.contains("not a terminal"), "{err}");
    // No escape sequence was written, and the store was not created.
    assert!(!s.db().exists(), "nothing is opened before the terminal check");
}

#[test]
fn the_store_is_shared_with_the_gateway_library() {
    // What `rd-mcp` itself reads (the library under `POST /sessions {"device": …}`) is what
    // the CLI wrote: same files, same API, the password round-trips.
    let s = Scratch::new();
    assert_eq!(add(&s, "tablet", "206909769", "aws.example.com:21116", None, PW).0, 0);
    let store = s.store();
    let names: Vec<String> = store.list().unwrap().into_iter().map(|d| d.name).collect();
    assert_eq!(names, ["tablet"]);
    assert_eq!(store.password(&store.get("tablet").unwrap()).unwrap().as_str(), PW);
    assert!(s.db().exists() && s.key().exists());
    let md = std::fs::metadata(s.key()).unwrap();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(md.permissions().mode() & 0o777, 0o600);
}
