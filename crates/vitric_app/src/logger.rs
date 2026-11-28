//! The file logger and the panic hook (spec section 7.6). We write them ourselves, so
//! there is no `env_logger`.
//!
//! The log is `<local data>/logs/vitric.log`. When it is larger than 1 MB at launch, it
//! moves to `vitric.old.log`. A panic writes `crash-<time>.log` in the same folder.

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use log::{LevelFilter, Log, Metadata, Record};

const LOG_FILE: &str = "vitric.log";
const OLD_LOG_FILE: &str = "vitric.old.log";
const MAX_LOG_BYTES: u64 = 1024 * 1024;

pub struct FileLogger {
    file: Mutex<File>,
    /// Also write each line to stderr. Debug builds do this.
    echo: bool,
}

impl FileLogger {
    /// Opens `<logs>/vitric.log` for append, and creates the folder.
    pub fn open(logs: &Path) -> std::io::Result<FileLogger> {
        std::fs::create_dir_all(logs)?;
        let path = logs.join(LOG_FILE);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
            std::fs::rename(&path, logs.join(OLD_LOG_FILE))?;
        }
        let file = File::options().create(true).append(true).open(&path)?;
        Ok(FileLogger {
            file: Mutex::new(file),
            echo: cfg!(debug_assertions),
        })
    }
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record) {
        let line = format!(
            "{} {:<5} {}: {}\n",
            format_utc(SystemTime::now()),
            record.level(),
            record.target(),
            record.args()
        );
        if self.echo {
            eprint!("{line}");
        }
        if let Ok(mut file) = self.file.lock() {
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {
        if let Ok(mut file) = self.file.lock() {
            let _ = file.flush();
        }
    }
}

/// Starts the file logger at level Info. If the log file cannot be opened, Vitric runs
/// without a log, and says so on stderr.
pub fn init(logs: &Path) {
    match FileLogger::open(logs) {
        Ok(logger) => {
            if log::set_boxed_logger(Box::new(logger)).is_ok() {
                log::set_max_level(LevelFilter::Info);
            }
        }
        Err(e) => eprintln!("vitric: cannot open the log in {}: {e}", logs.display()),
    }
}

/// Writes a crash log for each panic, then runs the default hook. It does not write
/// recovery copies. Only the autosave path writes them (spec section 6.3).
pub fn install_panic_hook(logs: PathBuf) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let report = format!(
            "{info}\n\nbacktrace:\n{}",
            std::backtrace::Backtrace::force_capture()
        );
        match write_crash_log(&logs, &report, SystemTime::now()) {
            Ok(path) => log::error!("panic, crash log in {}", path.display()),
            Err(e) => eprintln!("vitric: cannot write the crash log: {e}"),
        }
        log::logger().flush();
        default_hook(info);
    }));
}

/// Writes `report` to `<logs>/crash-<time>.log`, and returns the path.
pub fn write_crash_log(logs: &Path, report: &str, now: SystemTime) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(logs)?;
    // Windows does not permit `:` in a file name.
    let path = logs.join(format!("crash-{}.log", format_utc(now).replace(':', "-")));
    std::fs::write(&path, format!("{report}\n"))?;
    Ok(path)
}

/// `time` as UTC in ISO 8601, with milliseconds: `2025-11-26T05:20:00.123Z`.
/// Times before 1970 give the 1970 start.
pub fn format_utc(time: SystemTime) -> String {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since_epoch.as_secs();
    let (year, month, day) = civil_from_days(secs / 86_400);
    let rest = secs % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        since_epoch.subsec_millis()
    )
}

/// The Gregorian date of a day count since 1970-01-01, from Howard Hinnant's
/// `civil_from_days` algorithm, for days on or after 1970.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use vitric_vault::testutil::TempDir;

    use super::*;

    fn at(millis: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(millis)
    }

    #[test]
    fn format_utc_gives_iso_8601() {
        assert_eq!(format_utc(at(0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_utc(at(951_782_400_000)), "2000-02-29T00:00:00.000Z");
        assert_eq!(
            format_utc(at(1_764_134_400_123)),
            "2025-11-26T05:20:00.123Z"
        );
        assert_eq!(
            format_utc(at(4_102_444_799_000)),
            "2099-12-31T23:59:59.000Z"
        );
    }

    #[test]
    fn the_logger_appends_one_line_per_record() {
        let dir = TempDir::new();
        let logger = FileLogger::open(dir.path()).unwrap();
        logger.log(
            &Record::builder()
                .level(log::Level::Warn)
                .target("vitric_app::test")
                .args(format_args!("disk full"))
                .build(),
        );
        logger.flush();
        drop(logger);
        let logger = FileLogger::open(dir.path()).unwrap();
        logger.log(
            &Record::builder()
                .level(log::Level::Info)
                .target("t")
                .args(format_args!("second"))
                .build(),
        );
        logger.flush();
        let text = std::fs::read_to_string(dir.path().join(LOG_FILE)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].ends_with(" WARN  vitric_app::test: disk full"),
            "{}",
            lines[0]
        );
        assert!(lines[1].ends_with(" INFO  t: second"), "{}", lines[1]);
    }

    #[test]
    fn a_large_log_moves_to_the_old_log_at_open() {
        let dir = TempDir::new();
        let big = vec![b'x'; MAX_LOG_BYTES as usize + 1];
        dir.write(LOG_FILE, &big);
        let _logger = FileLogger::open(dir.path()).unwrap();
        assert_eq!(
            std::fs::metadata(dir.path().join(LOG_FILE)).unwrap().len(),
            0
        );
        assert_eq!(
            std::fs::metadata(dir.path().join(OLD_LOG_FILE))
                .unwrap()
                .len(),
            MAX_LOG_BYTES + 1
        );
    }

    #[test]
    fn crash_logs_get_a_time_in_the_name() {
        let dir = TempDir::new();
        let logs = dir.path().join("logs");
        let path = write_crash_log(&logs, "boom", at(1_764_134_400_123)).unwrap();
        assert_eq!(path, logs.join("crash-2025-11-26T05-20-00.123Z.log"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "boom\n");
    }
}
