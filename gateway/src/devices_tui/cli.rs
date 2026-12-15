//! Command line of `rd-mcp-devices`: flags, subcommands, and the non-interactive commands.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use crate::config::{default_devices_db, default_devices_key};
use crate::devices::{DeviceInput, Store};

/// Where the message of a failure goes (stderr); nothing here prints to stdout except `list`
/// and `path`.
pub const PROGRAM: &str = "rd-mcp-devices";

#[derive(Parser, Debug)]
#[command(
    name = PROGRAM,
    version,
    about = "Manage the device store of rd-mcp (remote devices by name, passwords encrypted at rest)",
    long_about = None,
    after_help = "Without a subcommand: a terminal UI that lists the devices and adds, edits or \
removes them. The password is never shown."
)]
pub struct Cli {
    /// SQLite file of the device store. Same default as rd-mcp: `~/.config/rd-mcp/devices.db`
    #[arg(long, global = true)]
    pub devices_db: Option<PathBuf>,

    /// Master key file of the device store. Same default as rd-mcp: `~/.config/rd-mcp/devices.key`
    #[arg(long, global = true)]
    pub devices_key: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Print the devices, one per line, without passwords: `name<TAB>target_id<TAB>server`.
    /// The server column is empty for a device that uses RustDesk's public server
    List,
    /// Add a device. The password is read from stdin (one line), never from the command line
    Add(AddArgs),
    /// Remove a device
    Remove {
        /// Name of the device to remove
        #[arg(long = "name", value_name = "NAME")]
        name: String,
    },
    /// Print the database and master key files in use
    Path,
}

#[derive(clap::Args, Debug)]
pub struct AddArgs {
    /// Name of the new device (unique, shown in listings)
    #[arg(long = "name", value_name = "NAME")]
    pub name: String,

    /// RustDesk ID of the remote machine
    #[arg(long = "target-id", value_name = "ID")]
    pub target_id: String,

    /// Rendezvous server, `host` (= `host:21116`) or `host:port`. Omit it for a device on
    /// RustDesk's public server
    #[arg(long = "server", value_name = "HOST[:PORT]")]
    pub server: Option<String>,

    /// Rendezvous server key. A device-level setting, not a secret
    #[arg(long = "key", value_name = "KEY")]
    pub key: Option<String>,

    /// Read the password from stdin (exactly one line). There is no `--password`: a command
    /// line is public
    #[arg(long = "password-stdin", required = true)]
    pub password_stdin: bool,
}

impl Cli {
    /// The database file: the flag, or rd-mcp's built-in default.
    pub fn db_path(&self) -> PathBuf {
        self.devices_db.clone().unwrap_or_else(default_devices_db)
    }

    /// The master key file: the flag, or rd-mcp's built-in default.
    pub fn key_path(&self) -> PathBuf {
        self.devices_key.clone().unwrap_or_else(default_devices_key)
    }
}

/// `list`: one line per device, `name<TAB>target_id<TAB>server` (tab-separated: a name may hold
/// spaces). The server column is empty for a device on RustDesk's public server (the line then
/// ends with two tabs). No key and no password.
pub fn cmd_list(store: &Store, out: &mut String) -> Result<(), String> {
    for d in store.list().map_err(err)? {
        out.push_str(&d.name);
        out.push('\t');
        out.push_str(&d.target_id);
        out.push('\t');
        out.push_str(&d.server);
        out.push('\n');
    }
    Ok(())
}

/// The password as `add` accepts it: the first line of stdin, without its line ending.
pub fn read_password_stdin(stdin: &mut dyn BufRead) -> Result<String, String> {
    let mut line = String::new();
    let n = stdin.read_line(&mut line).map_err(|e| format!("cannot read the password from stdin: {e}"))?;
    if n == 0 {
        return Err("no password on stdin (--password-stdin reads one line)".into());
    }
    if line.ends_with('\n') {
        line.pop();
    }
    if line.ends_with('\r') {
        line.pop();
    }
    if line.is_empty() {
        return Err("the password on stdin is empty".into());
    }
    Ok(line)
}

/// `add`. The values are validated by the store, with the store's own messages.
pub fn cmd_add(store: &Store, args: &AddArgs, stdin: &mut dyn BufRead) -> Result<String, String> {
    let password = read_password_stdin(stdin)?;
    let input = DeviceInput {
        target_id: args.target_id.clone(),
        server: args.server.clone().unwrap_or_default(),
        key: args.key.clone().unwrap_or_default(),
    };
    let d = store.insert(&args.name, &input, &password).map_err(err)?;
    let server = if d.server.is_empty() { "RustDesk public server" } else { d.server.as_str() };
    Ok(format!("added device '{}' ({}, {})", d.name, d.target_id, server))
}

/// `remove`. An unknown name is an error.
pub fn cmd_remove(store: &Store, name: &str) -> Result<String, String> {
    store.delete(name).map_err(err)?;
    Ok(format!("removed device '{name}'"))
}

/// `path`: two lines, `db <path>` and `key <path>`.
pub fn cmd_path(db: &Path, key: &Path, out: &mut String) {
    out.push_str("db ");
    out.push_str(&db.display().to_string());
    out.push('\n');
    out.push_str("key ");
    out.push_str(&key.display().to_string());
    out.push('\n');
}

/// A store error as one line. (A `DeviceError` never carries a password, a key or ciphertext.)
pub fn err(e: crate::devices::DeviceError) -> String {
    e.message().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("devices.db"), &dir.path().join("devices.key")).unwrap();
        (dir, store)
    }

    fn input(id: &str, server: &str) -> DeviceInput {
        DeviceInput { target_id: id.into(), server: server.into(), key: String::new() }
    }

    fn add_args(name: &str, id: &str, server: Option<&str>) -> AddArgs {
        AddArgs { name: name.into(), target_id: id.into(), server: server.map(str::to_string), key: None, password_stdin: true }
    }

    fn stdin(s: &str) -> std::io::Cursor<String> {
        std::io::Cursor::new(s.to_string())
    }

    #[test]
    fn defaults_come_from_rd_mcp_config() {
        let cli = Cli::try_parse_from(["rd-mcp-devices"]).unwrap();
        assert_eq!(cli.db_path(), default_devices_db());
        assert_eq!(cli.key_path(), default_devices_key());
        let cli = Cli::try_parse_from(["rd-mcp-devices", "--devices-db", "/d/x.db", "list"]).unwrap();
        assert_eq!(cli.db_path(), PathBuf::from("/d/x.db"));
        assert_eq!(cli.key_path(), default_devices_key());
    }

    #[test]
    fn there_is_no_password_flag_and_password_stdin_is_required() {
        let e = Cli::try_parse_from(["rd-mcp-devices", "add", "--name", "a", "--target-id", "1", "--password", "x"]).unwrap_err();
        assert_eq!(e.kind(), clap::error::ErrorKind::UnknownArgument);
        let e = Cli::try_parse_from(["rd-mcp-devices", "add", "--name", "a", "--target-id", "1"]).unwrap_err();
        assert_eq!(e.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn list_and_path_print_no_password() {
        let (_dir, store) = temp_store();
        store.insert("pc one", &input("123456789", "h.example:21116"), "test-pw-1").unwrap();
        let mut out = String::new();
        cmd_list(&store, &mut out).unwrap();
        assert_eq!(out, "pc one\t123456789\th.example:21116\n");
        store.insert("pub", &input("987654321", ""), "test-pw-2").unwrap();
        store.insert("v6", &input("987654322", "[::1]"), "test-pw-3").unwrap();
        let mut out = String::new();
        cmd_list(&store, &mut out).unwrap();
        assert_eq!(out, "pc one\t123456789\th.example:21116\npub\t987654321\t\nv6\t987654322\t[::1]:21116\n");
        let mut out = String::new();
        cmd_path(Path::new("/d/x.db"), Path::new("/d/x.key"), &mut out);
        assert_eq!(out, "db /d/x.db\nkey /d/x.key\n");
    }

    #[test]
    fn add_reads_the_password_from_one_line_and_reports_duplicates() {
        let (_dir, store) = temp_store();
        let msg = cmd_add(&store, &add_args("pc", "123", Some("h.example:21116")), &mut stdin("test-pw-1\nextra\n")).unwrap();
        assert!(!msg.contains("test-pw-1"));
        assert_eq!(store.password(&store.get("pc").unwrap()).unwrap().as_str(), "test-pw-1");
        let e = cmd_add(&store, &add_args("pc", "456", Some("h.example:21116")), &mut stdin("test-pw-2\n")).unwrap_err();
        assert!(e.contains("already a device named 'pc'"), "{e}");
        assert!(!e.contains("test-pw-2"));
        // Validation errors come from the store, as its own messages.
        let e = cmd_add(&store, &add_args("pc2", "12 3", Some("h.example:21116")), &mut stdin("test-pw-1\n")).unwrap_err();
        assert!(e.starts_with("target_id:"), "{e}");
        // No --server: the stock RustDesk public server; a bare host gets the default port.
        let msg = cmd_add(&store, &add_args("pc2", "123", None), &mut stdin("test-pw-1\n")).unwrap();
        assert!(msg.contains("public server") && !msg.contains("test-pw-1"), "{msg}");
        assert_eq!(store.get("pc2").unwrap().server, "");
        cmd_add(&store, &add_args("pc3", "123", Some("host")), &mut stdin("test-pw-1\n")).unwrap();
        assert_eq!(store.get("pc3").unwrap().server, "host:21116");
        let e = cmd_add(&store, &add_args("pc4", "123", Some("host:")), &mut stdin("test-pw-1\n")).unwrap_err();
        assert!(e.starts_with("server:"), "{e}");
    }

    #[test]
    fn password_stdin_edge_cases() {
        assert_eq!(read_password_stdin(&mut stdin("test-pw-1")).unwrap(), "test-pw-1");
        assert_eq!(read_password_stdin(&mut stdin("test-pw-1\r\n")).unwrap(), "test-pw-1");
        assert_eq!(read_password_stdin(&mut stdin(" test-pw-1 \n")).unwrap(), " test-pw-1 ");
        assert!(read_password_stdin(&mut stdin("")).unwrap_err().contains("no password"));
        assert!(read_password_stdin(&mut stdin("\n")).unwrap_err().contains("empty"));
    }

    #[test]
    fn remove_known_and_unknown() {
        let (_dir, store) = temp_store();
        store.insert("pc", &input("123", "h.example:21116"), "test-pw-1").unwrap();
        assert_eq!(cmd_remove(&store, "pc").unwrap(), "removed device 'pc'");
        assert!(store.get("pc").is_err());
        assert!(cmd_remove(&store, "pc").unwrap_err().contains("no such device"));
    }
}
