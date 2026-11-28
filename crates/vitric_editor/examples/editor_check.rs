//! Opens a real window with the editor, on the real platform and GPU backend.
//!
//! `--bench` opens a 1 MB note, types 200 chars in the middle, and reports the time of
//! each keystroke (edit, layout and paint). The target is less than 16 ms (spec section 4,
//! success criterion 2). It only reports. It fails only when it cannot run, or after 30 s.
//!
//! The real-window smoke test is `cargo run -p vitric_app --example app_check`. It types
//! into the same editor inside the whole app.
//!
//! Run with: `cargo run --release -p vitric_editor --example editor_check -- --bench`

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, AsyncWindowContext, Bounds, Entity, Focusable, Keystroke, WindowBounds,
    WindowOptions, px, size,
};
use vitric_editor::Editor;
use vitric_text::{Buffer, Selection};

const BENCH_KEYSTROKES: usize = 200;
const TARGET: Duration = Duration::from_millis(16);

fn main() {
    if std::env::args().nth(1).as_deref() != Some("--bench") {
        eprintln!("usage: editor_check --bench");
        std::process::exit(2);
    }
    gpui_platform::application().run(|cx: &mut App| {
        vitric_editor::init(cx);
        let watchdog = cx.background_executor().clone();
        cx.spawn(async move |_| {
            watchdog.timer(Duration::from_secs(30)).await;
            eprintln!("editor_check: no result after 30 s");
            std::process::exit(1);
        })
        .detach();

        let text = bench_note();
        let bounds = Bounds::centered(None, size(px(900.), px(700.)), cx);
        let window = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                let editor = cx.new(|cx| Editor::full(Buffer::from_text(&text, false), cx));
                window.focus(&editor.focus_handle(cx), cx);
                let task_editor = editor.clone();
                window
                    .spawn(cx, async move |cx| {
                        let result = run_bench(task_editor, cx).await;
                        match result {
                            Ok(report) => {
                                println!("{report}");
                                cx.update(|_, cx| cx.quit()).ok();
                            }
                            Err(error) => {
                                eprintln!("editor_check failed: {error}");
                                std::process::exit(1);
                            }
                        }
                    })
                    .detach();
                editor
            },
        );
        if let Err(error) = window {
            eprintln!("editor_check: cannot open a window: {error}");
            std::process::exit(1);
        }
        cx.activate(true);
    });
}

/// Waits until the window has drawn a frame after this call.
async fn next_frame(cx: &mut AsyncWindowContext) -> Result<(), String> {
    let (tx, rx) = futures::channel::oneshot::channel();
    cx.update(|window, _| {
        window.on_next_frame(move |_, _| {
            tx.send(()).ok();
        });
        window.refresh();
    })
    .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())
}

fn keystroke(key: &str, cx: &mut AsyncWindowContext) -> Result<Keystroke, String> {
    let os = cx
        .update(|_, cx| cx.platform_info().os)
        .map_err(|e| e.to_string())?;
    Keystroke::parse_with_os(key, os).map_err(|e| format!("{e:?}"))
}

async fn run_bench(editor: Entity<Editor>, cx: &mut AsyncWindowContext) -> Result<String, String> {
    next_frame(cx).await?;
    cx.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let middle = e.buffer().len_chars() / 2;
            e.set_selection(Selection::cursor(middle), cx);
        })
    })
    .map_err(|e| e.to_string())?;
    next_frame(cx).await?;

    let x = keystroke("x", cx)?;
    let mut costs = Vec::with_capacity(BENCH_KEYSTROKES);
    for _ in 0..BENCH_KEYSTROKES {
        let started = Instant::now();
        let x = x.clone();
        cx.update(|window, cx| {
            window.dispatch_keystroke(x, cx);
        })
        .map_err(|e| e.to_string())?;
        let edit = started.elapsed();
        next_frame(cx).await?;
        let frame = cx
            .update(|_, cx| editor.read(cx).last_frame_cost())
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        costs.push(edit + frame);
    }
    costs.sort();
    let p50 = costs[costs.len() / 2];
    let p95 = costs[costs.len() * 95 / 100];
    let max = costs[costs.len() - 1];
    let verdict = if p95 < TARGET { "PASS" } else { "SLOW" };
    Ok(format!(
        "keystroke: {BENCH_KEYSTROKES} keys in a 1 MB note, p50 {:.2} ms, p95 {:.2} ms, \
         max {:.2} ms (target p95 < 16 ms) {verdict}",
        ms(p50),
        ms(p95),
        ms(max)
    ))
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.
}

/// About 1 MB of markdown-like text in 20,000 lines.
fn bench_note() -> String {
    let mut text = String::with_capacity(1_050_000);
    for i in 0..20_000 {
        text.push_str(&format!(
            "Line {i:05}: some **markdown** text with a [[link]] and words.\n"
        ));
    }
    text
}
