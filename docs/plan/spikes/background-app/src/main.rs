use gpui::{ActivationPolicy, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, WindowOptions, QuitMode, div};
use std::{io::{BufRead, BufReader, Write}, os::unix::net::UnixListener};
struct V;
impl Render for V { fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div().size_full().child("spike") } }
fn main() {
    let sock = std::env::args().nth(1).unwrap();
    let app = gpui_platform::application().with_quit_mode(QuitMode::Explicit);
    app.run(move |cx| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let menu = tray_icon::menu::Menu::new();
        menu.append(&tray_icon::menu::MenuItem::new("Pause agents", true, None)).unwrap();
        let icon = tray_icon::Icon::from_rgba([255u8,255,255,255].repeat(18*18), 18, 18).unwrap();
        let tray = tray_icon::TrayIconBuilder::new().with_menu(Box::new(menu)).with_icon(icon).with_icon_as_template(true).build();
        let tray_ok = tray.is_ok(); std::mem::forget(tray);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, std::sync::mpsc::Sender<String>)>();
        std::thread::spawn(move || {
            let _ = std::fs::remove_file(&sock);
            for s in UnixListener::bind(&sock).unwrap().incoming() {
                let mut s = s.unwrap(); let mut l = String::new(); BufReader::new(s.try_clone().unwrap()).read_line(&mut l).unwrap();
                let (a, b) = std::sync::mpsc::channel(); tx.send((l.trim().into(), a)).unwrap();
                let _ = writeln!(s, "{}", b.recv().unwrap());
            }
        });
        cx.spawn(async move |cx| {
            while let Some((cmd, reply)) = rx.recv().await {
                let out = cx.update(|cx| {
                    match cmd.as_str() {
                        "open" => { cx.set_activation_policy(ActivationPolicy::Regular); cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| V)).detach(); cx.activate(true); }
                        "close" => { for w in cx.windows() { let _ = w.update(cx, |_, w, _| w.remove_window()); } cx.set_activation_policy(ActivationPolicy::Accessory); }
                        "quit" => cx.quit(),
                        _ => {}
                    }
                    format!("{cmd}: windows={} tray={tray_ok}", cx.windows().len())
                });
                let _ = reply.send(format!("{out:?}"));
            }
        }).detach();
    });
}
