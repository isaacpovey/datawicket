use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{BufRead, BufReader, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use aws_lc_rs::digest::{Context, SHA256, SHA256_OUTPUT_LEN};
use datawicket_core::agent::ScriptIdentity;
use libc::pid_t;

use crate::{error::IdentityError, platform::macos};

const LARGEST_SCRIPT: u64 = 32 * 1024 * 1024;

/// A program that runs whatever script it is given, so its signature says nothing about what
/// it does.
#[derive(Debug, PartialEq, Eq)]
pub struct Interpreter {
    name: &'static str,
    /// Arguments that may come before the script. None of them loads other code or takes the
    /// next argument as its value. Any other argument there means the script is not known.
    options: &'static [&'static str],
    /// The same, for options with their value attached.
    option_prefixes: &'static [&'static str],
}

const INTERPRETERS: &[Interpreter] = &[
    Interpreter {
        name: "node",
        options: &["--enable-source-maps", "--no-deprecation", "--no-warnings"],
        option_prefixes: &["--max-old-space-size="],
    },
    Interpreter {
        name: "python",
        options: &["-B", "-E", "-I", "-s", "-u"],
        option_prefixes: &[],
    },
    Interpreter {
        name: "bun",
        options: &["run"],
        option_prefixes: &[],
    },
    Interpreter {
        name: "deno",
        options: &["run", "-A"],
        option_prefixes: &["--allow-"],
    },
    Interpreter {
        name: "java",
        options: &["-jar"],
        option_prefixes: &["-Xmx", "-Xms"],
    },
    without_options("ruby"),
    without_options("perl"),
    without_options("php"),
    without_options("sh"),
    without_options("bash"),
    without_options("zsh"),
    without_options("dash"),
    without_options("fish"),
    without_options("ksh"),
    without_options("csh"),
    without_options("tcsh"),
    without_options("nu"),
    without_options("elvish"),
    without_options("pwsh"),
    without_options("lua"),
    without_options("luajit"),
    without_options("pypy"),
    without_options("julia"),
    without_options("tclsh"),
    without_options("expect"),
    without_options("dotnet"),
    without_options("wish"),
    without_options("nodejs"),
    without_options("pythonw"),
    without_options("jruby"),
    without_options("graalpy"),
    without_options("guile"),
    without_options("racket"),
    without_options("octave"),
    without_options("xonsh"),
    without_options("mksh"),
    without_options("yash"),
    without_options("qjs"),
    without_options("wasmtime"),
    without_options("frankenphp"),
];

const fn without_options(name: &'static str) -> Interpreter {
    Interpreter {
        name,
        options: &[],
        option_prefixes: &[],
    }
}

impl Interpreter {
    /// Finds `node` in `node22`, `python` in `Python` and `python3.14`, and `java` in `net.java.openjdk.java`.
    pub fn named(name: &str) -> Option<&'static Self> {
        let last_part = name.rsplit('.').next().unwrap_or(name);
        [name, last_part].into_iter().find_map(|part| {
            let letters = part
                .split(|each: char| !each.is_ascii_alphabetic())
                .next()?;
            INTERPRETERS
                .iter()
                .find(|interpreter| interpreter.name.eq_ignore_ascii_case(letters))
        })
    }

    /// The script that `process` was started with. A process can overwrite its own arguments,
    /// so this tells scripts apart but cannot stop one that sets out to pass for another.
    pub fn script_of(&self, process: pid_t) -> Result<ScriptIdentity, IdentityError> {
        let arguments =
            parse_arguments(&macos::raw_arguments(process)?).ok_or(IdentityError::NoScript)?;
        let script = arguments
            .get(1..)
            .and_then(|arguments| self.script(arguments))
            .ok_or(IdentityError::NoScript)?;
        RunningScript {
            path: macos::working_folder(process)?.join(script),
            started_at: macos::started_at(process)?,
        }
        .identify()
    }

    /// The first argument that is not a known option. A bare word such as `test` can be a
    /// command of the interpreter, so a script needs a dot or a slash in its name.
    fn script<'a>(&self, arguments: &'a [OsString]) -> Option<&'a OsStr> {
        let script = arguments.iter().find(|each| !self.is_option(each))?;
        let bytes = script.as_bytes();
        let looks_like_a_file = bytes.iter().any(|byte| matches!(byte, b'.' | b'/'));
        (looks_like_a_file && !bytes.starts_with(b"-")).then_some(script)
    }

    fn is_option(&self, argument: &OsStr) -> bool {
        argument.to_str().is_some_and(|argument| {
            self.options.contains(&argument)
                || self
                    .option_prefixes
                    .iter()
                    .any(|prefix| argument.starts_with(prefix))
        })
    }
}

/// Reads what `KERN_PROCARGS2` gives: the number of arguments, the program's path filled up with
/// zeros to a multiple of 8 bytes, then each argument with a zero after it.
fn parse_arguments(raw: &[u8]) -> Option<Vec<OsString>> {
    let (count, strings) = raw.split_first_chunk()?;
    let count = usize::try_from(i32::from_ne_bytes(*count)).ok()?;
    let path_length = strings.iter().position(|byte| *byte == 0)?;
    let arguments: Vec<OsString> = strings
        .get((path_length + 1).next_multiple_of(8)..)?
        .split(|byte| *byte == 0)
        .take(count)
        .map(|argument| OsStr::from_bytes(argument).to_owned())
        .collect();
    (arguments.len() == count).then_some(arguments)
}

struct RunningScript {
    path: PathBuf,
    /// Seconds and nanoseconds since 1970.
    started_at: (i64, i64),
}

impl RunningScript {
    fn identify(&self) -> Result<ScriptIdentity, IdentityError> {
        let path = self
            .path
            .canonicalize()
            .map_err(IdentityError::ScriptUnreadable)?;
        let script = open_script(&path)?;
        let sha256 = hash(&script)?;
        // Read after the content, so a change made in between is noticed. Nobody can set this
        // time back, unlike the time of the last write.
        let file = script.metadata().map_err(IdentityError::ScriptUnreadable)?;
        if (file.ctime(), file.ctime_nsec()) > self.started_at {
            return Err(IdentityError::ScriptChanged);
        }
        Ok(ScriptIdentity { path, sha256 })
    }
}

fn open_script(path: &Path) -> Result<File, IdentityError> {
    let script = File::options()
        .read(true)
        // Opening a named pipe would otherwise wait for someone to write to it.
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(IdentityError::ScriptUnreadable)?;
    match script.metadata() {
        Ok(file) if file.is_file() => Ok(script),
        Ok(_) => Err(IdentityError::NoScript),
        Err(error) => Err(IdentityError::ScriptUnreadable(error)),
    }
}

/// A piece at a time, because many agents can connect at once.
fn hash(script: impl Read) -> Result<[u8; 32], IdentityError> {
    let mut limited = BufReader::new(script.take(LARGEST_SCRIPT));
    let mut hash = Context::new(&SHA256);
    loop {
        let read = limited
            .fill_buf()
            .map_err(IdentityError::ScriptUnreadable)?;
        if read.is_empty() {
            break;
        }
        hash.update(read);
        let length = read.len();
        limited.consume(length);
    }
    if limited.get_ref().limit() == 0 {
        return Err(IdentityError::ScriptTooLarge);
    }
    let mut sha256 = [0; SHA256_OUTPUT_LEN];
    sha256.copy_from_slice(hash.finish().as_ref());
    Ok(sha256)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::{self, Repeat, Take},
        iter,
        os::unix::fs::symlink,
    };

    use super::*;

    fn script_argument(interpreter: &str, arguments: &[&str]) -> Option<String> {
        let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
        Interpreter::named(interpreter)
            .unwrap()
            .script(&arguments)
            .map(|script| script.to_str().unwrap().to_owned())
    }

    #[test]
    fn interpreters_are_known_by_file_name_and_by_signing_identifier() {
        for (name, expected) in [
            ("node", Some("node")),
            ("node22", Some("node")),
            ("Python", Some("python")),
            ("python3.14", Some("python")),
            ("com.apple.python3", Some("python")),
            ("net.java.openjdk.java", Some("java")),
            ("bun", Some("bun")),
            ("bash", Some("bash")),
            ("lua-55554944", Some("lua")),
            ("tclsh8.6", Some("tclsh")),
            ("dotnet", Some("dotnet")),
            ("wish8.6", Some("wish")),
            ("nodejs", Some("nodejs")),
            ("pythonw3.14", Some("pythonw")),
            ("jruby", Some("jruby")),
            ("graalpy", Some("graalpy")),
            ("guile-3.0", Some("guile")),
            ("racket", Some("racket")),
            ("octave", Some("octave")),
            ("xonsh", Some("xonsh")),
            ("mksh", Some("mksh")),
            ("yash", Some("yash")),
            ("qjs", Some("qjs")),
            ("wasmtime", Some("wasmtime")),
            ("frankenphp", Some("frankenphp")),
            ("com.anthropic.claude-code", None),
            ("codex", None),
            ("2.1.354", None),
            ("agent-node", None),
            ("", None),
        ] {
            assert_eq!(
                Interpreter::named(name).map(|interpreter| interpreter.name),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn the_script_is_found_only_behind_known_options() {
        for (interpreter, arguments, expected) in [
            ("node", &["agent.js", "--port", "1"][..], Some("agent.js")),
            (
                "node",
                &["--no-warnings", "/a/agent.js"],
                Some("/a/agent.js"),
            ),
            ("node", &["--max-old-space-size=8192", "a.js"], Some("a.js")),
            ("node", &["--require", "known.js", "evil.js"], None),
            ("node", &["-r", "known.js", "evil.js"], None),
            ("node", &["--import=evil.js", "known.js"], None),
            ("node", &["-e", "evil()", "known.js"], None),
            ("node", &["--eval=evil()", "known.js"], None),
            ("node", &["-", "known.js"], None),
            ("node", &["--", "known.js"], None),
            ("node", &["inspect", "evil.js"], None),
            ("node", &["", "known.js"], None),
            ("node", &[], None),
            ("python", &["-u", "agent.py"], Some("agent.py")),
            ("python", &["-c", "evil()", "known.py"], None),
            ("python", &["-m", "evil.module"], None),
            ("python", &["-W", "known.py", "evil.py"], None),
            ("bun", &["run", "agent.ts"], Some("agent.ts")),
            ("bun", &["test", "known.ts"], None),
            ("deno", &["run", "--allow-net", "a.ts"], Some("a.ts")),
            ("deno", &["eval", "evil()"], None),
            ("java", &["-jar", "agent.jar"], Some("agent.jar")),
            ("java", &["-cp", "evil.jar", "known.jar"], None),
            ("dotnet", &["agent.dll", "--port"], Some("agent.dll")),
            ("dotnet", &["run", "--project", "a.csproj"], None),
            ("dotnet", &["exec", "agent.dll"], None),
            ("perl", &["-e", "evil()", "known.pl"], None),
            ("bash", &["-c", "evil", "known.sh"], None),
        ] {
            assert_eq!(
                script_argument(interpreter, arguments).as_deref(),
                expected,
                "{interpreter} {arguments:?}"
            );
        }
    }

    /// As the kernel lays them out.
    fn raw(count: i32, path: &str, rest: &str) -> Vec<u8> {
        let padding = (path.len() + 1).next_multiple_of(8) - path.len();
        count
            .to_ne_bytes()
            .into_iter()
            .chain(path.bytes())
            .chain(iter::repeat_n(0, padding))
            .chain(rest.bytes())
            .collect()
    }

    #[test]
    fn arguments_are_counted_from_the_right_place() {
        for (raw, expected) in [
            (
                raw(2, "/bin/node", "node\0a.js\0HOME=/\0"),
                Some(vec!["node", "a.js"]),
            ),
            (
                raw(2, "/bin/nod", "node\0a.js\0"),
                Some(vec!["node", "a.js"]),
            ),
            (
                raw(3, "/bin/node", "\0evil.js\0known.js\0"),
                Some(vec!["", "evil.js", "known.js"]),
            ),
            (raw(9, "/bin/node", "node\0a.js\0"), None),
            (raw(-1, "/bin/node", "node\0a.js\0"), None),
            (vec![1, 0], None),
            (vec![1, 0, 0, 0, b'/'], None),
        ] {
            let parsed = parse_arguments(&raw);
            assert_eq!(
                parsed,
                expected.map(|words| words.into_iter().map(OsString::from).collect())
            );
        }
    }

    const LONG_AFTER: (i64, i64) = (i64::MAX, 0);

    fn identify(path: PathBuf) -> Result<ScriptIdentity, IdentityError> {
        RunningScript {
            path,
            started_at: LONG_AFTER,
        }
        .identify()
    }

    #[test]
    fn a_script_is_its_real_path_and_its_content() {
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("agent.js");
        let link = folder.path().join("link.js");
        fs::write(&script, "one").unwrap();
        symlink(&script, &link).unwrap();

        let first = identify(script.clone()).unwrap();
        assert_eq!(first.path, script.canonicalize().unwrap());
        assert_eq!(identify(link).unwrap(), first);

        fs::write(&script, "two").unwrap();
        let second = identify(script).unwrap();
        assert_eq!(second.path, first.path);
        assert_ne!(second.sha256, first.sha256);
    }

    #[test]
    fn a_script_changed_after_it_started_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("agent.js");
        fs::write(&path, "one").unwrap();
        let written = fs::metadata(&path).unwrap();
        let started_at = (written.ctime(), written.ctime_nsec());
        let running = RunningScript { path, started_at };
        assert!(running.identify().is_ok());

        fs::write(&running.path, "two").unwrap();
        File::open(&running.path)
            .unwrap()
            .set_modified(written.modified().unwrap())
            .unwrap();
        assert!(matches!(
            running.identify(),
            Err(IdentityError::ScriptChanged)
        ));
    }

    /// Fails when it is asked for a lot at once.
    struct SmallReads(Take<Repeat>);

    impl Read for SmallReads {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            assert!(buffer.len() <= 64 * 1024, "{}", buffer.len());
            self.0.read(buffer)
        }
    }

    #[test]
    fn a_large_script_is_not_held_in_memory() {
        let script = SmallReads(io::repeat(b'a').take(1_000_000));
        let expected = "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0";
        let found: String = hash(script)
            .unwrap()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn what_cannot_be_read_as_a_script_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);

        assert!(matches!(
            identify(path("missing.js")),
            Err(IdentityError::ScriptUnreadable(_))
        ));
        assert!(matches!(
            identify(folder.path().to_owned()),
            Err(IdentityError::NoScript)
        ));

        let large = File::create(path("large.js")).unwrap();
        large.set_len(LARGEST_SCRIPT).unwrap();
        assert!(matches!(
            identify(path("large.js")),
            Err(IdentityError::ScriptTooLarge)
        ));
    }
}
