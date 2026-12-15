//! The add / edit form: its state, its validation, and saving it through the store.
//!
//! Pure logic (no terminal): the UI in `ui.rs` owns a [`Form`] and feeds it keys.

use crate::config::{normalize_server, validate_server};
use crate::devices::{Device, DeviceInput, Store};

/// The fields, in tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    TargetId,
    Server,
    Key,
    Password,
}

/// The fields, in tab order.
pub const FIELDS: [Field; 5] = [Field::Name, Field::TargetId, Field::Server, Field::Key, Field::Password];

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Field::Name => "name",
            Field::TargetId => "target ID",
            Field::Server => "server",
            Field::Key => "key",
            Field::Password => "password",
        }
    }

    /// Shown under the field list while it has the focus.
    pub fn hint(self, mode: Mode) -> &'static str {
        match (self, mode) {
            (Field::Name, Mode::Add) => "unique name you will use as {\"device\": \"<name>\"}",
            (Field::Name, Mode::Edit) => "the name cannot be changed: remove the device and add it again under a new name",
            (Field::TargetId, _) => "the RustDesk ID of the remote machine: digits only",
            (Field::Server, _) => "rendezvous server, host[:port] (empty = RustDesk public server)",
            (Field::Key, _) => "the rendezvous server key; empty = none",
            (Field::Password, Mode::Add) => "hidden while you type; never shown again",
            (Field::Password, Mode::Edit) => "hidden while you type; leave empty to keep the current password",
        }
    }
}

/// Add a device, or change an existing one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Add,
    Edit,
}

/// The most characters accepted in one field (keeps the input on screen).
pub const FIELD_MAX_CHARS: usize = 64;

/// The form. The password is kept in memory until the form closes (saved or cancelled); it is
/// only ever drawn as `*`. There is no `Debug`, so it cannot be printed by accident.
pub struct Form {
    pub mode: Mode,
    /// The device being changed (`Mode::Edit`).
    pub editing: String,
    pub name: String,
    pub target_id: String,
    pub server: String,
    pub key: String,
    pub password: String,
    /// Index into [`FIELDS`].
    pub focus: usize,
    pub error: Option<String>,
}

impl Form {
    /// An empty form for a new device.
    pub fn new_add() -> Self {
        Form { mode: Mode::Add, editing: String::new(), name: String::new(), target_id: String::new(), server: String::new(), key: String::new(), password: String::new(), focus: 0, error: None }
    }

    /// A form that changes `device`. The password starts empty: empty keeps the current one.
    pub fn new_edit(device: &Device) -> Self {
        let mut f = Form::new_add();
        f.mode = Mode::Edit;
        f.editing = device.name.clone();
        f.name = device.name.clone();
        f.target_id = device.target_id.clone();
        f.server = device.server.clone();
        f.key = device.key.clone();
        // The name is read-only on edit, so the focus starts at the target ID.
        f.focus = 1;
        f
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The focused field.
    pub fn focused(&self) -> Field {
        FIELDS[self.focus]
    }

    /// The name cannot change on edit (it is bound into the encrypted password).
    pub fn is_editable(&self, field: Field) -> bool {
        !(self.mode == Mode::Edit && field == Field::Name)
    }

    pub fn get(&self, field: Field) -> &str {
        match field {
            Field::Name => &self.name,
            Field::TargetId => &self.target_id,
            Field::Server => &self.server,
            Field::Key => &self.key,
            Field::Password => &self.password,
        }
    }

    /// The text drawn in a field. The password is drawn as one `*` per character, never the
    /// character itself.
    pub fn display(&self, field: Field) -> String {
        match field {
            Field::Password => "*".repeat(self.password.chars().count()),
            _ => self.get(field).to_string(),
        }
    }

    /// Type one character into the focused field. Control characters are dropped.
    pub fn push_char(&mut self, c: char) {
        self.error = None;
        if c.is_control() {
            return;
        }
        let field = self.focused();
        let v = self.value_mut(field);
        if v.chars().count() < FIELD_MAX_CHARS {
            v.push(c);
        }
    }

    /// Empty the focused field (`Ctrl+U`), e.g. to type a new value over the current one. On
    /// edit, clearing the password leaves it empty, which keeps the stored one.
    pub fn clear_focused(&mut self) {
        self.error = None;
        self.value_mut(self.focused()).clear();
    }

    /// Backspace in the focused field.
    pub fn backspace(&mut self) {
        self.error = None;
        self.value_mut(self.focused()).pop();
    }

    fn value_mut(&mut self, field: Field) -> &mut String {
        match field {
            Field::Name => &mut self.name,
            Field::TargetId => &mut self.target_id,
            Field::Server => &mut self.server,
            Field::Key => &mut self.key,
            Field::Password => &mut self.password,
        }
    }

    /// Focus the next editable field (wraps around).
    pub fn focus_next(&mut self) {
        self.step_focus(self.focus, |i| (i + 1) % FIELDS.len())
    }

    /// Focus the previous editable field (wraps around).
    pub fn focus_prev(&mut self) {
        self.step_focus(self.focus, |i| (i + FIELDS.len() - 1) % FIELDS.len())
    }

    /// Move the focus, starting from `start` in the direction given by `next`. On edit the name
    /// is skipped; when `start` itself is not editable, `next` decides the direction.
    fn step_focus(&mut self, start: usize, next: impl Fn(usize) -> usize) {
        let mut i = start;
        for _ in 0..FIELDS.len() {
            i = next(i);
            if self.is_editable(FIELDS[i]) {
                self.focus = i;
                return;
            }
        }
    }

    /// Check the form before saving. The message is shown inside the TUI; it never contains the
    /// password.
    pub fn validate(&self, store: &Store) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("the name must not be empty".into());
        }
        if name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err("the name must be 1..=64 characters without control characters".into());
        }
        if self.mode == Mode::Add && store.get(name).is_ok() {
            return Err(format!("there is already a device named '{name}'"));
        }
        if self.target_id.is_empty() {
            return Err("the target ID must not be empty".into());
        }
        if self.target_id.len() > 32 || !self.target_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err("the target ID must be 1..=32 digits".into());
        }
        self.server_value().map_err(|e| format!("the server is not valid: {e}"))?;
        if self.key.contains('\0') {
            return Err("the key contains a NUL byte".into());
        }
        if self.mode == Mode::Add && self.password.is_empty() {
            return Err("the password must not be empty".into());
        }
        if self.password.contains('\0') {
            return Err("the password contains a NUL byte".into());
        }
        Ok(())
    }

    /// The server as typed, without surrounding spaces: empty = RustDesk's public server,
    /// `host` means `host:21116`.
    fn server_value(&self) -> Result<String, String> {
        let server = self.server.trim();
        if server.is_empty() {
            return Ok(String::new());
        }
        let server = normalize_server(server);
        validate_server(&server)?;
        Ok(server)
    }

    fn input(&self) -> DeviceInput {
        // The value was validated first (`validate`), so this cannot fail here.
        DeviceInput { target_id: self.target_id.clone(), server: self.server_value().unwrap_or_default(), key: self.key.clone() }
    }

    /// Validate, then write through the encrypted store. Returns the name of the device.
    /// On edit with an empty password the stored password is kept (it is not decrypted here).
    pub fn save(&self, store: &Store) -> Result<String, String> {
        self.validate(store)?;
        let name = if self.mode == Mode::Add { self.name.trim() } else { self.editing.as_str() };
        let res = match self.mode {
            Mode::Add => store.insert(name, &self.input(), &self.password),
            Mode::Edit => store.update(name, Some(&self.input()), if self.password.is_empty() { None } else { Some(&self.password) }),
        };
        // On edit an empty field keeps the stored value, so an emptied server is set explicitly.
        let res = match (res, self.mode == Mode::Edit && self.server_value().is_ok_and(|s| s.is_empty())) {
            (Ok(_), true) => store.set_server(name, ""),
            (r, _) => r,
        };
        res.map(|_| name.to_string()).map_err(|e| e.message().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("devices.db"), &dir.path().join("devices.key")).unwrap();
        (dir, store)
    }

    fn filled() -> Form {
        let mut f = Form::new_add();
        f.name = "office-pc".into();
        f.target_id = "123456789".into();
        f.server = "rd.example.com:21116".into();
        f.key = "abc".into();
        f.password = "test-pw-1".into();
        f
    }

    fn error(f: &Form, store: &Store) -> String {
        f.validate(store).unwrap_err()
    }

    #[test]
    fn a_filled_form_is_valid_and_saves_through_the_store() {
        let (_dir, store) = temp_store();
        let f = filled();
        assert_eq!(f.validate(&store), Ok(()));
        assert_eq!(f.save(&store).unwrap(), "office-pc");
        let d = store.get("office-pc").unwrap();
        assert_eq!((d.target_id.as_str(), d.server.as_str(), d.key.as_str()), ("123456789", "rd.example.com:21116", "abc"));
        assert_eq!(store.password(&d).unwrap().as_str(), "test-pw-1");
    }

    #[test]
    fn empty_name() {
        let (_dir, store) = temp_store();
        for name in ["", "   "] {
            let mut f = filled();
            f.name = name.into();
            assert!(error(&f, &store).contains("name must not be empty"));
            assert!(f.save(&store).is_err());
        }
        let mut f = filled();
        f.name = "a\nb".into();
        assert!(error(&f, &store).contains("control characters"));
    }

    #[test]
    fn duplicate_name_only_matters_on_add() {
        let (_dir, store) = temp_store();
        store.insert("office-pc", &DeviceInput { target_id: "1".into(), server: "h:1".into(), key: String::new() }, "test-pw-1").unwrap();
        let f = filled();
        assert!(error(&f, &store).contains("already a device named 'office-pc'"));
        assert!(f.save(&store).is_err(), "a duplicate is not written");
        // On edit the form carries the device's own name, which is not a duplicate.
        let e = Form::new_edit(&store.get("office-pc").unwrap());
        assert_eq!(e.mode(), Mode::Edit);
        assert!(!e.is_editable(Field::Name));
        assert_eq!(e.focused(), Field::TargetId);
        assert_eq!(e.validate(&store), Ok(()));
    }

    #[test]
    fn target_id_must_be_digits() {
        let (_dir, store) = temp_store();
        for id in ["", "12 3", "123abc", "12-3", "１２３", "123456789012345678901234567890123"] {
            let mut f = filled();
            f.target_id = id.into();
            assert!(error(&f, &store).contains("target ID"), "{id:?}");
            assert!(f.save(&store).is_err());
        }
        let mut f = filled();
        f.target_id = "0".into();
        assert_eq!(f.validate(&store), Ok(()));
    }

    #[test]
    fn an_empty_server_is_valid_and_means_the_public_server() {
        let (_dir, store) = temp_store();
        let mut f = filled();
        f.server = "   ".into();
        assert_eq!(f.validate(&store), Ok(()));
        assert_eq!(f.save(&store).unwrap(), "office-pc");
        assert_eq!(store.get("office-pc").unwrap().server, "");
        // A host without a port is saved with the default port.
        let mut f = filled();
        f.name = "portless".into();
        f.server = " hbbs.example.com ".into();
        assert_eq!(f.save(&store).unwrap(), "portless");
        assert_eq!(store.get("portless").unwrap().server, "hbbs.example.com:21116");
        let mut f = filled();
        f.name = "v6".into();
        f.server = "[::1]".into();
        f.save(&store).unwrap();
        assert_eq!(store.get("v6").unwrap().server, "[::1]:21116");
        // On edit, emptying the field switches the device to the public server.
        let mut e = Form::new_edit(&store.get("portless").unwrap());
        e.server.clear();
        assert_eq!(e.validate(&store), Ok(()));
        assert_eq!(e.save(&store).unwrap(), "portless");
        let d = store.get("portless").unwrap();
        assert_eq!(d.server, "");
        assert_eq!(store.password(&d).unwrap().as_str(), "test-pw-1");
    }

    #[test]
    fn server_is_validated() {
        let (_dir, store) = temp_store();
        for s in ["host:", ":21116", "host:port"] {
            let mut f = filled();
            f.server = s.into();
            assert!(error(&f, &store).contains("server is not valid"), "{s:?}");
        }
    }

    #[test]
    fn password_required_on_add() {
        let (_dir, store) = temp_store();
        let mut f = filled();
        f.password = String::new();
        assert!(error(&f, &store).contains("password must not be empty"));
        assert!(f.save(&store).is_err());
        assert!(store.list().unwrap().is_empty());
        let mut f = filled();
        f.password = "test-pw-1".into();
        assert_eq!(f.save(&store).unwrap(), "office-pc");
    }

    #[test]
    fn edit_with_an_empty_password_keeps_the_current_one() {
        let (_dir, store) = temp_store();
        filled().save(&store).unwrap();
        // Change the server, leave the password empty.
        let mut e = Form::new_edit(&store.get("office-pc").unwrap());
        assert!(e.password.is_empty());
        e.server = "other.example:21116".into();
        e.target_id = "987654321".into();
        assert_eq!(e.validate(&store), Ok(()));
        assert_eq!(e.save(&store).unwrap(), "office-pc");
        let d = store.get("office-pc").unwrap();
        assert_eq!((d.server.as_str(), d.target_id.as_str()), ("other.example:21116", "987654321"));
        assert_eq!(store.password(&d).unwrap().as_str(), "test-pw-1");
    }

    #[test]
    fn edit_with_a_new_password_replaces_it() {
        let (_dir, store) = temp_store();
        filled().save(&store).unwrap();
        let mut e = Form::new_edit(&store.get("office-pc").unwrap());
        e.password = "test-pw-2".into();
        e.save(&store).unwrap();
        assert_eq!(store.password(&store.get("office-pc").unwrap()).unwrap().as_str(), "test-pw-2");
    }

    #[test]
    fn edit_validates_the_other_fields_and_reports_store_errors() {
        let (_dir, store) = temp_store();
        filled().save(&store).unwrap();
        let mut e = Form::new_edit(&store.get("office-pc").unwrap());
        e.target_id = "1a".into();
        assert!(error(&e, &store).contains("target ID"));
        // The device vanished under the form: the store's message, no panic.
        let mut e = Form::new_edit(&store.get("office-pc").unwrap());
        e.target_id = "42".into();
        store.delete("office-pc").unwrap();
        assert_eq!(e.save(&store).unwrap_err(), "no such device");
    }

    #[test]
    fn a_store_error_never_echoes_the_password() {
        let (_dir, store) = temp_store();
        // A form that fails validation must not put the password into the message.
        let mut f = filled();
        f.name = "x".repeat(65);
        f.password = "never-print-me".into();
        let msg = f.validate(&store).unwrap_err();
        assert!(msg.contains("name"));
        assert!(!msg.contains("never-print-me"));
        // The same for a store error on save.
        filled().save(&store).unwrap();
        let mut e = Form::new_edit(&store.get("office-pc").unwrap());
        e.password = "never-print-me".into();
        store.delete("office-pc").unwrap();
        assert!(!e.save(&store).unwrap_err().contains("never-print-me"));
    }

    #[test]
    fn typing_and_masking() {
        let mut f = Form::new_add();
        for c in "ab".chars() {
            f.push_char(c);
        }
        f.backspace();
        f.push_char('c');
        assert_eq!(f.name, "ac");
        assert_eq!(f.display(Field::Name), "ac");
        // To the password field (last one).
        for _ in 0..4 {
            f.focus_next();
        }
        assert_eq!(f.focused(), Field::Password);
        for c in "test-pw-1".chars() {
            f.push_char(c);
        }
        assert_eq!(f.display(Field::Password), "*********");
        assert_ne!(f.display(Field::Password), f.password);
        f.backspace();
        assert_eq!(f.password, "test-pw-");
        f.push_char('\u{7}');
        assert_eq!(f.password, "test-pw-");
        // Wraps around to the first field.
        f.focus_next();
        assert_eq!(f.focused(), Field::Name);
        f.focus_prev();
        assert_eq!(f.focused(), Field::Password);
    }

    #[test]
    fn the_name_is_skipped_on_edit() {
        let (_dir, store) = temp_store();
        filled().save(&store).unwrap();
        let mut e = Form::new_edit(&store.get("office-pc").unwrap());
        for c in "zz".chars() {
            e.push_char(c);
        }
        assert_eq!((e.name.as_str(), e.target_id.as_str()), ("office-pc", "123456789zz"));
        e.focus_prev();
        assert_eq!(e.focused(), Field::Password, "back from the target ID wraps past the name");
        e.focus_next();
        assert_eq!(e.focused(), Field::TargetId);
    }

    #[test]
    fn clearing_a_field() {
        let (_dir, store) = temp_store();
        filled().save(&store).unwrap();
        let mut e = Form::new_edit(&store.get("office-pc").unwrap());
        e.error = Some("x".into());
        e.clear_focused();
        assert_eq!((e.target_id.as_str(), e.name.as_str()), ("", "office-pc"));
        assert!(e.error.is_none());
        e.target_id = "555".into();
        e.focus_next();
        e.clear_focused();
        assert!(e.server.is_empty());
        assert_eq!(e.validate(&store), Ok(()), "an empty server is fine, as is an empty password on edit");
        e.server = "h.example:21118".into();
        assert_eq!(e.validate(&store), Ok(()));
    }

    #[test]
    fn field_length_is_capped() {
        let mut f = Form::new_add();
        for _ in 0..100 {
            f.push_char('x');
        }
        assert_eq!(f.name.chars().count(), FIELD_MAX_CHARS);
    }

    #[test]
    fn hints() {
        assert!(Field::Password.hint(Mode::Edit).contains("leave empty to keep the current password"));
        assert!(Field::Password.hint(Mode::Add).contains("hidden"));
        assert!(Field::TargetId.hint(Mode::Add).contains("digits only"));
    }
}
