//! The `vitric` binary. See `vitric_app::cli` for the options.

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, AsyncWindowContext, Bounds, Entity, QuitMode, TitlebarOptions,
    WindowBounds, WindowOptions, px, size,
};
use vitric_app::cli::{Args, USAGE};
use vitric_app::dirs::AppDirs;
use vitric_app::logger;
use vitric_app::root::Root;
use vitric_app::state_files::{self, AppConfig};

/// Spec section 4, success criterion 3.
const STARTUP_TARGET: Duration = Duration::from_millis(500);

fn main() {
    let started = Instant::now();
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("vitric: {error}\n{USAGE}");
            std::process::exit(2);
        }
    };
    let dirs = AppDirs::from_env();
    match &dirs {
        Some(dirs) => {
            logger::init(&dirs.logs());
            logger::install_panic_hook(dirs.logs());
        }
        None => eprintln!("vitric: no config folder for this user, so there is no log"),
    }
    log::info!("Vitric {} starts", env!("CARGO_PKG_VERSION"));
    let config: AppConfig = dirs
        .as_ref()
        .map(|d| state_files::load(&d.config_file()))
        .unwrap_or_default();
    // The last vault opens only when it still exists. If not, the picker shows.
    let vault = args
        .vault
        .clone()
        .or(config.last_vault.filter(|p| p.is_dir()));

    gpui_platform::application().run(move |cx: &mut App| {
        vitric_app::init(cx);
        cx.set_quit_mode(QuitMode::LastWindowClosed);
        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Vitric".into()),
                ..Default::default()
            }),
            app_id: Some("vitric".into()),
            ..Default::default()
        };
        let measure = args.measure_startup;
        let window = cx.open_window(options, move |window, cx| {
            let root = cx.new(|cx| Root::new(dirs, vault, true, window, cx));
            if measure {
                let measured = root.clone();
                window
                    .spawn(cx, async move |cx| {
                        measure_startup(started, measured, cx).await
                    })
                    .detach();
            }
            root
        });
        if let Err(error) = window {
            log::error!("cannot open a window: {error:#}");
            eprintln!("vitric: cannot open a window: {error:#}");
            std::process::exit(1);
        }
        cx.activate(true);
    });
}

/// Prints the time to the first frame and to the first frame with the complete tree,
/// then quits. It gives up after 30 s.
async fn measure_startup(started: Instant, root: Entity<Root>, cx: &mut AsyncWindowContext) {
    let mut first_frame = None;
    while started.elapsed() < Duration::from_secs(30) {
        let (tx, rx) = futures::channel::oneshot::channel();
        let drawn = cx.update(|window, _| {
            window.on_next_frame(move |_, _| {
                tx.send(Instant::now()).ok();
            });
            window.refresh();
        });
        if drawn.is_err() {
            return;
        }
        let Ok(frame) = rx.await else {
            return;
        };
        let first = *first_frame.get_or_insert(frame - started);
        let tree_ready = cx
            .update(|_, cx| {
                root.read(cx)
                    .workspace()
                    .is_some_and(|w| w.read(cx).file_tree().read(cx).tree().is_some())
            })
            .unwrap_or(false);
        if tree_ready {
            let verdict = if first < STARTUP_TARGET {
                "PASS"
            } else {
                "SLOW"
            };
            println!(
                "startup: first frame {:.0} ms (target < 500 ms) {verdict}, tree ready {:.0} ms",
                first.as_secs_f64() * 1000.,
                (frame - started).as_secs_f64() * 1000.
            );
            cx.update(|_, cx| cx.quit()).ok();
            return;
        }
    }
    eprintln!("startup: the tree was not ready after 30 s");
    std::process::exit(1);
}
