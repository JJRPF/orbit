//! The key on Linux that Chromium encrypts cookies and saved passwords with:
//! an entry of Orbit's own in the keyring, and bringing a profile over to it.
//!
//! Left alone, Chromium keeps its key in the Secret Service entry of
//! application "chromium", labelled "Chromium Safe Storage": the same entry
//! for every unbranded Chromium on the machine, Chromium itself included. An
//! Orbit that used it shared every secret with them, and where Chromium's
//! entry was reset Orbit was signed out everywhere. Both names are fixed in
//! Chromium, and the engine cannot be told another entry as on the Mac
//! ([`crate::keychain`]). Nor does the secret portal help: Chromium asks it as
//! `org.chromium.Chromium` whatever the app, so its secret is shared too.
//!
//! What can be changed is what the engine sends. It reaches the keyring
//! through the system's libdbus, which it links dynamically, so this
//! executable defines one of libdbus's functions itself ([`rename`]) and the
//! engine's calls come here first. In the Secret Service's messages it turns
//! Chromium's names into Orbit's, [`APPLICATION`] and [`LABEL`], and passes
//! everything else on untouched.
//!
//! A profile from before has everything encrypted with the key in Chromium's
//! entry. Before the engine starts, Orbit makes its own entry with a new
//! secret, encrypts each value in the profile again with it, and only then
//! has the names changed: until then the engine keeps to Chromium's entry, as
//! it would otherwise find no entry of Orbit's, make one with a new secret
//! and read nothing of the profile. Chromium's entry is only read. Orbit's
//! own calls go through zbus, not libdbus, so they are never renamed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

/// Orbit's entry. Changing either name signs everyone out: the key stays
/// behind under the old one.
const APPLICATION: &str = "orbit-browser";
const LABEL: &str = "Orbit Browser Safe Storage";

/// Chromium's entry, as an unbranded Chromium names it.
const CHROMIUM_APPLICATION: &str = "chromium";
const CHROMIUM_LABEL: &str = "Chromium Safe Storage";

/// The schema Chromium gives its entry, and Orbit gives its own so that it
/// is made as the engine would have made it.
const SCHEMA: &str = "chrome_libsecret_os_crypt_password_v2";

/// What a value encrypted with an entry's key starts with.
const TAG: &[u8] = b"v11";

/// What Chromium writes in a profile on its first run, so a profile that has
/// it has been used.
const WRITTEN_ON_FIRST_RUN: &str = "Local State";

/// The databases in a Chromium profile with encrypted values in them.
const DATABASES: &[&str] = &[
    "Cookies",
    "Network/Cookies",
    "Login Data",
    "Login Data For Account",
    "Web Data",
    "Account Web Data",
];

/// How long the keyring may take to answer, which includes the user typing
/// its password where it is locked.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

/// Brings the profile over to Orbit's own entry if it is not yet, and if it
/// is, has the engine use that entry. Has to run before the engine starts,
/// which looks for its key at once.
///
/// Whatever goes wrong is logged and left: the engine then uses Chromium's
/// entry as it would have without this, and the next launch tries again.
pub fn prepare(profile: &Path) {
    let mut progress = Progress::read(profile);
    if !progress.done {
        if !profile.join(WRITTEN_ON_FIRST_RUN).exists() {
            // A new profile has nothing under Chromium's key: the engine
            // makes Orbit's entry on its first run.
            progress.done = true;
        } else if desktop_with_kwallet() {
            // Chromium keeps its key in KWallet there, which this does not
            // bring over: the profile stays on Chromium's entry.
            log::info!("KDE: cookies stay on Chromium's KWallet entry");
            return;
        } else if another_copy_running(profile) {
            // Its databases are open; the next launch brings them over.
            return;
        } else if let Err(error) = bring_over(profile, &mut progress) {
            log::warn!("left the profile on Chromium's keyring entry for now: {error}");
            return;
        }
        if let Err(error) = progress.write(profile) {
            // Without the record the next launch would do it all again,
            // with Orbit's entry by then made by the engine.
            log::warn!("could not record the keyring move: {error}");
            return;
        }
    }
    rename::start();
}

/// Where the move is recorded: a line for each database brought over, and
/// `done` once it is all done.
#[derive(Default)]
struct Progress {
    databases: Vec<String>,
    done: bool,
}

impl Progress {
    const FILE: &str = "Orbit Keyring";

    fn read(profile: &Path) -> Self {
        let text = std::fs::read_to_string(profile.join(Self::FILE)).unwrap_or_default();
        let mut progress = Self::default();
        for line in text.lines() {
            match line {
                "done" => progress.done = true,
                "" => {}
                database => progress.databases.push(database.to_string()),
            }
        }
        progress
    }

    fn write(&self, profile: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(profile)?;
        let mut text: String = self
            .databases
            .iter()
            .map(|database| format!("{database}\n"))
            .collect();
        if self.done {
            text.push_str("done\n");
        }
        let partial = profile.join(format!("{}.partial", Self::FILE));
        std::fs::write(&partial, text)?;
        std::fs::rename(partial, profile.join(Self::FILE))
    }
}

/// Makes Orbit's entry, if an earlier launch has not, and encrypts every
/// database again with its key, recording each as it is done.
fn bring_over(profile: &Path, progress: &mut Progress) -> Result<(), String> {
    let keyring = secret_service::Keyring::open()?;
    let chromium = keyring.find(CHROMIUM_APPLICATION)?;
    let own = match keyring.find(APPLICATION)? {
        // Made by a launch that stopped part of the way.
        Some(secret) => secret,
        None => {
            let secret = crypto::new_secret()?;
            keyring.create(APPLICATION, LABEL, &secret)?;
            log::info!("made the keyring entry {LABEL}");
            secret
        }
    };
    let Some(chromium) = chromium else {
        // Never had Chromium's entry: nothing in the profile can be read.
        progress.done = true;
        return Ok(());
    };
    let keys = Keys {
        chromium: crypto::key(&chromium),
        own: crypto::key(&own),
    };
    for database in databases(profile) {
        let name = database
            .strip_prefix(profile)
            .unwrap_or(&database)
            .to_string_lossy()
            .into_owned();
        if progress.databases.contains(&name) {
            continue;
        }
        let count = reencrypt(&database, &keys)
            .map_err(|error| format!("{}: {error}", database.display()))?;
        if count > 0 {
            log::info!("brought {count} values in {name} over to {LABEL}");
        }
        progress.databases.push(name);
        progress.write(profile).map_err(|error| error.to_string())?;
    }
    progress.done = true;
    Ok(())
}

/// Whether Chromium picks KWallet over the Secret Service, as it does on KDE.
fn desktop_with_kwallet() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    desktop
        .split(':')
        .any(|name| name.eq_ignore_ascii_case("KDE"))
}

/// Whether another Orbit has the profile open: Chromium's lock is a link to
/// `<host>-<pid>`, left behind by a copy that crashed.
fn another_copy_running(profile: &Path) -> bool {
    let Ok(target) = std::fs::read_link(profile.join("SingletonLock")) else {
        return false;
    };
    let target = target.to_string_lossy();
    let Some(pid) = target
        .rsplit('-')
        .next()
        .and_then(|pid| pid.parse::<i32>().ok())
    else {
        return false;
    };
    // SAFETY: signal 0 sends nothing; it only asks whether the process exists.
    pid != std::process::id() as i32 && unsafe { libc::kill(pid, 0) } == 0
}

/// The databases of every Chromium profile in Orbit's: `Default` and any
/// `Profile <n>`.
fn databases(profile: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(profile) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name != "Default" && !name.starts_with("Profile ") {
            continue;
        }
        for database in DATABASES {
            let path = entry.path().join(database);
            if path.is_file() {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// The key a profile's data is in now and the one it is to be in.
struct Keys {
    chromium: [u8; 16],
    own: [u8; 16],
}

/// Every BLOB column of every table, as (table, column).
fn blob_columns(database: &rusqlite::Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let tables: Vec<String> = database
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut columns = Vec::new();
    for table in tables {
        let mut info = database.prepare(&format!("PRAGMA table_info({})", quoted(&table)))?;
        let blobs: Vec<String> = info
            .query_map([], |row| {
                Ok((row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })?
            .filter_map(Result::ok)
            .filter(|(_, kind)| kind.eq_ignore_ascii_case("BLOB"))
            .map(|(name, _)| name)
            .collect();
        columns.extend(blobs.into_iter().map(|column| (table.clone(), column)));
    }
    Ok(columns)
}

/// An SQL identifier, quoted.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Encrypts every `v11` value in a database again with Orbit's key, all in
/// one transaction. A value Chromium's key does not open is left as it is:
/// it could not be read before either. Returns how many were brought over.
fn reencrypt(database: &Path, keys: &Keys) -> rusqlite::Result<usize> {
    let mut connection = rusqlite::Connection::open_with_flags(
        database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    connection.busy_timeout(Duration::from_secs(2))?;
    let transaction = connection.transaction()?;
    let mut count = 0;
    for (table, column) in blob_columns(&transaction)? {
        let select = format!(
            "SELECT rowid, {c} FROM {t} WHERE substr({c}, 1, {}) = ?1",
            TAG.len(),
            t = quoted(&table),
            c = quoted(&column),
        );
        // A table WITHOUT ROWID has none to select; Chromium makes none.
        let Ok(mut statement) = transaction.prepare(&select) else {
            continue;
        };
        let rows: Vec<(i64, Vec<u8>)> = statement
            .query_map([TAG], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        drop(statement);
        let update = format!(
            "UPDATE {} SET {} = ?1 WHERE rowid = ?2",
            quoted(&table),
            quoted(&column)
        );
        for (rowid, value) in rows {
            let Some(plain) = crypto::decrypt(&keys.chromium, &value) else {
                continue;
            };
            let sealed = crypto::encrypt(&keys.own, &plain);
            transaction.execute(&update, rusqlite::params![sealed, rowid])?;
            count += 1;
        }
    }
    transaction.commit()?;
    Ok(count)
}

mod secret_service {
    //! `org.freedesktop.secrets`, the way Chromium uses it: entries in the
    //! default collection, found by their application attribute.

    use super::*;

    const DESTINATION: &str = "org.freedesktop.secrets";
    const PATH: &str = "/org/freedesktop/secrets";
    const SERVICE: &str = "org.freedesktop.Secret.Service";
    const COLLECTION: &str = "org.freedesktop.Secret.Collection";

    pub struct Keyring {
        connection: Connection,
        collection: OwnedObjectPath,
        session: OwnedObjectPath,
    }

    fn error(error: zbus::Error) -> String {
        error.to_string()
    }

    impl Keyring {
        pub fn open() -> Result<Self, String> {
            let connection = Connection::session().map_err(error)?;
            let collection: OwnedObjectPath = connection
                .call_method(
                    Some(DESTINATION),
                    PATH,
                    Some(SERVICE),
                    "ReadAlias",
                    &("default",),
                )
                .map_err(error)?
                .body()
                .deserialize()
                .map_err(error)?;
            if collection.as_str() == "/" {
                return Err("the keyring has no default collection".into());
            }
            let (_, session): (OwnedValue, OwnedObjectPath) = connection
                .call_method(
                    Some(DESTINATION),
                    PATH,
                    Some(SERVICE),
                    "OpenSession",
                    &("plain", Value::from("")),
                )
                .map_err(error)?
                .body()
                .deserialize()
                .map_err(error)?;
            Ok(Self {
                connection,
                collection,
                session,
            })
        }

        /// The secret of the first entry of `application`, which is the one
        /// Chromium takes, or `None` if there is none.
        pub fn find(&self, application: &str) -> Result<Option<Vec<u8>>, String> {
            let attributes = HashMap::from([("application", application)]);
            let items: Vec<OwnedObjectPath> = self
                .connection
                .call_method(
                    Some(DESTINATION),
                    self.collection.as_str(),
                    Some(COLLECTION),
                    "SearchItems",
                    &(attributes,),
                )
                .map_err(error)?
                .body()
                .deserialize()
                .map_err(error)?;
            let Some(item) = items.into_iter().next() else {
                return Ok(None);
            };
            let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = self
                .connection
                .call_method(
                    Some(DESTINATION),
                    PATH,
                    Some(SERVICE),
                    "Unlock",
                    &(vec![&item],),
                )
                .map_err(error)?
                .body()
                .deserialize()
                .map_err(error)?;
            self.prompt(prompt)?;
            type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);
            let mut secrets: HashMap<OwnedObjectPath, Secret> = self
                .connection
                .call_method(
                    Some(DESTINATION),
                    PATH,
                    Some(SERVICE),
                    "GetSecrets",
                    &(vec![&item], &self.session),
                )
                .map_err(error)?
                .body()
                .deserialize()
                .map_err(error)?;
            secrets
                .remove(&item)
                .map(|(_, _, value, _)| value)
                .filter(|value| !value.is_empty())
                .map(Some)
                .ok_or_else(|| format!("the keyring gave no secret for {application}"))
        }

        /// Makes an entry as Chromium makes its own.
        pub fn create(&self, application: &str, label: &str, secret: &[u8]) -> Result<(), String> {
            let attributes = HashMap::from([("application", application), ("xdg:schema", SCHEMA)]);
            let properties: HashMap<&str, Value> = HashMap::from([
                (
                    "org.freedesktop.Secret.Item.Attributes",
                    Value::from(attributes),
                ),
                ("org.freedesktop.Secret.Item.Label", Value::from(label)),
            ]);
            let sealed = (
                &self.session,
                Vec::<u8>::new(),
                secret.to_vec(),
                "text/plain",
            );
            let (_, prompt): (OwnedObjectPath, OwnedObjectPath) = self
                .connection
                .call_method(
                    Some(DESTINATION),
                    self.collection.as_str(),
                    Some(COLLECTION),
                    "CreateItem",
                    &(properties, sealed, false),
                )
                .map_err(error)?
                .body()
                .deserialize()
                .map_err(error)?;
            self.prompt(prompt)?;
            // Behind a prompt the answer does not say what was made: look.
            match self.find(application)? {
                Some(stored) if stored == secret => Ok(()),
                _ => Err(format!("the keyring did not keep the entry {label}")),
            }
        }

        /// Where the keyring is locked it asks for its password: waits for
        /// that to be answered.
        fn prompt(&self, prompt: OwnedObjectPath) -> Result<(), String> {
            if prompt.as_str() == "/" {
                return Ok(());
            }
            let prompter = Proxy::new_owned(
                self.connection.clone(),
                DESTINATION,
                prompt,
                "org.freedesktop.Secret.Prompt",
            )
            .map_err(error)?;
            let mut signals = prompter.receive_signal("Completed").map_err(error)?;
            prompter.call_method("Prompt", &("",)).map_err(error)?;
            // A blocking signal iterator has no timeout of its own.
            let (send, receive) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = send.send(signals.next());
            });
            let message = match receive.recv_timeout(ANSWER_TIMEOUT) {
                Ok(Some(message)) => message,
                Ok(None) => return Err("the keyring's connection closed".into()),
                Err(_) => return Err("the keyring was not unlocked in time".into()),
            };
            let (dismissed, _): (bool, OwnedValue) = message.body().deserialize().map_err(error)?;
            if dismissed {
                return Err("the keyring was not unlocked".into());
            }
            Ok(())
        }
    }

    impl Drop for Keyring {
        fn drop(&mut self) {
            let _ = self.connection.call_method(
                Some(DESTINATION),
                self.session.as_str(),
                Some("org.freedesktop.Secret.Session"),
                "Close",
                &(),
            );
        }
    }
}

mod crypto {
    //! `v11` as Chromium's `os_crypt` does it: AES-128-CBC with a fixed IV,
    //! the key PBKDF2-HMAC-SHA1 of the entry's secret, one round, salted
    //! "saltysalt".

    use cbc::cipher::block_padding::Pkcs7;
    use cbc::cipher::{BlockDecryptMut as _, BlockEncryptMut as _, KeyIvInit as _};
    use ring::rand::{SecureRandom as _, SystemRandom};

    use super::TAG;

    const IV: [u8; 16] = [b' '; 16];

    pub fn key(secret: &[u8]) -> [u8; 16] {
        let mut key = [0; 16];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA1,
            std::num::NonZeroU32::MIN,
            b"saltysalt",
            secret,
            &mut key,
        );
        key
    }

    /// A secret as Chromium makes one: 16 random bytes, in base64.
    pub fn new_secret() -> Result<Vec<u8>, String> {
        use base64::Engine as _;
        let mut bytes = [0; 16];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| "no random bytes to be had")?;
        Ok(base64::engine::general_purpose::STANDARD
            .encode(bytes)
            .into_bytes())
    }

    /// Chromium also tries the key of an empty secret, which data written
    /// while its entry could not be read is in.
    pub fn decrypt(key: &[u8; 16], value: &[u8]) -> Option<Vec<u8>> {
        let sealed = value.strip_prefix(TAG)?;
        [*key, self::key(b"")].iter().find_map(|key| {
            let mut buffer = sealed.to_vec();
            cbc::Decryptor::<aes::Aes128>::new(key.into(), &IV.into())
                .decrypt_padded_mut::<Pkcs7>(&mut buffer)
                .ok()
                .map(<[u8]>::to_vec)
        })
    }

    pub fn encrypt(key: &[u8; 16], plain: &[u8]) -> Vec<u8> {
        let mut buffer = plain.to_vec();
        buffer.resize(plain.len() + 16, 0);
        let sealed = cbc::Encryptor::<aes::Aes128>::new(key.into(), &IV.into())
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, plain.len())
            .expect("a block more than the value is room for its padding");
        [TAG, sealed].concat()
    }
}

pub mod rename {
    //! The engine's calls into libdbus, met first here: a string sent to the
    //! Secret Service that names Chromium's entry is sent naming Orbit's.
    //!
    //! libcef finds `dbus_message_iter_append_basic` in this executable,
    //! which exports it (`build.rs`), before libdbus; this one passes every
    //! call on to libdbus's. Off until [`start`]: up to then nothing is
    //! changed.

    use std::cell::RefCell;
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;

    use super::{APPLICATION, CHROMIUM_APPLICATION, CHROMIUM_LABEL, LABEL};

    static ON: AtomicBool = AtomicBool::new(false);

    /// The engine's lookups, and the entry it makes, name Orbit's from now on.
    pub fn start() {
        if libdbus().is_none() {
            log::warn!("libdbus not found: the engine keeps to Chromium's keyring entry");
            return;
        }
        ON.store(true, Ordering::Release);
    }

    /// `DBUS_TYPE_STRING`, `'s'`.
    const STRING: c_int = b's' as c_int;

    type AppendBasic = unsafe extern "C" fn(*mut c_void, c_int, *const c_void) -> u32;
    type GetInterface = unsafe extern "C" fn(*mut c_void) -> *const c_char;

    struct Libdbus {
        append_basic: AppendBasic,
        get_interface: GetInterface,
    }

    fn libdbus() -> Option<&'static Libdbus> {
        static LIBDBUS: OnceLock<Option<Libdbus>> = OnceLock::new();
        LIBDBUS
            .get_or_init(|| {
                // SAFETY: looking up two functions by name, past this
                // executable: in libdbus, which libcef brings in.
                unsafe {
                    let append =
                        libc::dlsym(libc::RTLD_NEXT, c"dbus_message_iter_append_basic".as_ptr());
                    let interface =
                        libc::dlsym(libc::RTLD_NEXT, c"dbus_message_get_interface".as_ptr());
                    if append.is_null() || interface.is_null() {
                        return None;
                    }
                    Some(Libdbus {
                        append_basic: std::mem::transmute::<*mut c_void, AppendBasic>(append),
                        get_interface: std::mem::transmute::<*mut c_void, GetInterface>(interface),
                    })
                }
            })
            .as_ref()
    }

    thread_local! {
        /// The last string appended on this thread: the key a value that
        /// follows belongs to.
        static LAST: RefCell<String> = const { RefCell::new(String::new()) };
    }

    /// What to send instead of `value`, the string appended after `previous`
    /// to a message for `interface`, if anything.
    pub(super) fn replacement(
        interface: &str,
        previous: &str,
        value: &str,
    ) -> Option<&'static CStr> {
        static APPLICATION_C: OnceLock<CString> = OnceLock::new();
        static LABEL_C: OnceLock<CString> = OnceLock::new();
        if !interface.starts_with("org.freedesktop.Secret.") {
            return None;
        }
        if value == CHROMIUM_APPLICATION && previous == "application" {
            return Some(APPLICATION_C.get_or_init(|| CString::new(APPLICATION).unwrap()));
        }
        if value == CHROMIUM_LABEL {
            return Some(LABEL_C.get_or_init(|| CString::new(LABEL).unwrap()));
        }
        None
    }

    /// libdbus's `dbus_message_iter_append_basic`, which every string the
    /// engine sends goes through.
    ///
    /// # Safety
    ///
    /// As libdbus's: `iter` is a message iterator, and `value` points at a
    /// value of `kind`, for a string a pointer to a C string.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn dbus_message_iter_append_basic(
        iter: *mut c_void,
        kind: c_int,
        value: *const c_void,
    ) -> u32 {
        let Some(libdbus) = libdbus() else {
            // Nothing to pass it on to; libcef cannot have got this far.
            return 0;
        };
        if kind != STRING || value.is_null() || !ON.load(Ordering::Acquire) {
            // SAFETY: the caller's arguments, as they came.
            return unsafe { (libdbus.append_basic)(iter, kind, value) };
        }
        // SAFETY: a string's value is a pointer to a C string. A message
        // iterator starts with its message: `DBusMessageIter`'s first field
        // is `DBusMessageRealIter`'s `message`, in every libdbus.
        let (string, interface) = unsafe {
            let string = CStr::from_ptr(*value.cast::<*const c_char>());
            let message = *iter.cast::<*mut c_void>();
            let interface = (libdbus.get_interface)(message);
            let interface = (!interface.is_null()).then(|| CStr::from_ptr(interface));
            (string, interface)
        };
        let string = string.to_string_lossy();
        let interface = interface.map(CStr::to_string_lossy).unwrap_or_default();
        let swap = LAST.with(|last| {
            let mut last = last.borrow_mut();
            let swap = replacement(&interface, &last, &string);
            last.clear();
            last.push_str(&string);
            swap
        });
        match swap {
            Some(name) => {
                let pointer: *const c_char = name.as_ptr();
                // SAFETY: as above, with a string of our own that lives as
                // long as the process; libdbus copies it into the message.
                unsafe { (libdbus.append_basic)(iter, kind, (&raw const pointer).cast()) }
            }
            // SAFETY: the caller's arguments, as they came.
            None => unsafe { (libdbus.append_basic)(iter, kind, value) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_chromiums_entry_is_renamed() {
        let collection = "org.freedesktop.Secret.Collection";
        let rename = |interface, previous, value| {
            rename::replacement(interface, previous, value).map(|name| name.to_str().unwrap())
        };
        assert_eq!(
            rename(collection, "application", "chromium"),
            Some(APPLICATION)
        );
        assert_eq!(
            rename(
                collection,
                "org.freedesktop.Secret.Item.Label",
                CHROMIUM_LABEL
            ),
            Some(LABEL)
        );
        // The schema, another application's entry, the word elsewhere.
        assert_eq!(rename(collection, "xdg:schema", SCHEMA), None);
        assert_eq!(rename(collection, "application", "chrome"), None);
        assert_eq!(rename(collection, "xdg:schema", "chromium"), None);
        assert_eq!(
            rename("org.freedesktop.Notifications", "application", "chromium"),
            None
        );
        assert_eq!(rename("org.mpris.MediaPlayer2", "", CHROMIUM_LABEL), None);
    }

    /// The key of an empty secret is one Chromium hard codes.
    #[test]
    fn keys_are_derived_as_chromium_does() {
        let empty: String = crypto::key(b"")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(empty, "d0d0ec9c7d77d43ac54187fa4818d17f");
        let key = crypto::key(b"a secret");
        let sealed = crypto::encrypt(&key, b"cookie value");
        assert!(sealed.starts_with(b"v11"));
        assert_eq!(crypto::decrypt(&key, &sealed).unwrap(), b"cookie value");
        // Written while Chromium had no secret: the empty one's key.
        let empty = crypto::encrypt(&crypto::key(b""), b"x");
        assert_eq!(crypto::decrypt(&key, &empty).unwrap(), b"x");
        assert_eq!(crypto::decrypt(&key, b"v11 not sixteen"), None);
        let secret = crypto::new_secret().unwrap();
        assert_eq!(secret.len(), 24);
        assert_ne!(secret, crypto::new_secret().unwrap());
    }

    #[test]
    fn a_database_is_brought_over_and_only_what_chromiums_key_opens() {
        let dir = std::env::temp_dir().join(format!("orbit-keyring-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Default")).unwrap();
        let path = dir.join("Default/Cookies");
        let keys = Keys {
            chromium: crypto::key(b"chromium's"),
            own: crypto::key(b"orbit's"),
        };
        {
            let db = rusqlite::Connection::open(&path).unwrap();
            db.execute_batch(
                "CREATE TABLE cookies (name TEXT, encrypted_value BLOB, value TEXT);
                 CREATE TABLE meta (key TEXT, value BLOB);",
            )
            .unwrap();
            let readable = crypto::encrypt(&keys.chromium, b"signed in");
            let unreadable = crypto::encrypt(&crypto::key(b"reset"), b"lost");
            for (name, value) in [("a", readable), ("c", unreadable), ("d", Vec::new())] {
                db.execute(
                    "INSERT INTO cookies VALUES (?1, ?2, '')",
                    rusqlite::params![name, value],
                )
                .unwrap();
            }
            db.execute("INSERT INTO meta VALUES ('v', x'763131')", [])
                .unwrap();
        }
        assert_eq!(databases(&dir), vec![path.clone()]);
        assert_eq!(reencrypt(&path, &keys).unwrap(), 1);

        let db = rusqlite::Connection::open(&path).unwrap();
        let value = |name: &str| -> Vec<u8> {
            db.query_row(
                "SELECT encrypted_value FROM cookies WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(
            crypto::decrypt(&keys.own, &value("a")).unwrap(),
            b"signed in"
        );
        assert_ne!(
            crypto::decrypt(&keys.chromium, &value("a")).as_deref(),
            Some(&b"signed in"[..])
        );
        assert_eq!(
            crypto::decrypt(&crypto::key(b"reset"), &value("c")).unwrap(),
            b"lost"
        );
        assert!(value("d").is_empty());
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn progress_is_kept_between_launches() {
        let dir =
            std::env::temp_dir().join(format!("orbit-keyring-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fresh = Progress::read(&dir);
        assert!(!fresh.done && fresh.databases.is_empty());
        let mut progress = Progress::default();
        progress.databases.push("Default/Cookies".into());
        progress.write(&dir).unwrap();
        let read = Progress::read(&dir);
        assert_eq!(read.databases, ["Default/Cookies"]);
        assert!(!read.done);
        progress.done = true;
        progress.write(&dir).unwrap();
        assert!(Progress::read(&dir).done);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
