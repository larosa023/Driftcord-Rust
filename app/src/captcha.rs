//! hCaptcha for password login. It only runs as a web page, so this opens a
//! small window with a WebView2 view (Windows only) pointed at discord.com,
//! swaps the page for the captcha widget, and returns the solved token.

use dc_core::auth::{Captcha, CaptchaAnswer};
use gpui::App;

#[cfg(windows)]
pub fn solve(cx: &mut App, captcha: Captcha, on_done: impl FnOnce(Option<CaptchaAnswer>, &mut App) + 'static) {
    use gpui::{div, prelude::*, px, size, Bounds, WindowBounds, WindowOptions};

    struct CaptchaView {
        _webview: Option<wry::WebView>,
    }
    impl Render for CaptchaView {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().size_full().bg(gpui::rgb(0x1e1f22))
        }
    }

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Option<String>>();
    let js_str = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    let script = format!(
        r#"window.addEventListener('DOMContentLoaded', () => {{
  document.documentElement.innerHTML = '<head><style>html,body{{margin:0;height:100%;background:#1e1f22;display:flex;align-items:center;justify-content:center;font-family:Segoe UI;color:#ddd}}</style></head><body><div id="c"></div></body>';
  window.dcOnLoad = () => {{
    const id = hcaptcha.render('c', {{ sitekey: {key}, theme: 'dark', callback: (t) => window.ipc.postMessage(t), 'close-callback': () => window.ipc.postMessage('') }});
    const rq = {rq};
    if (rq) hcaptcha.setData(id, {{ rqdata: rq }});
  }};
  const s = document.createElement('script');
  s.src = 'https://js.hcaptcha.com/1/api.js?render=explicit&onload=dcOnLoad&recaptchacompat=off';
  document.head.appendChild(s);
}});"#,
        key = js_str(&captcha.sitekey),
        rq = js_str(captcha.rqdata.as_deref().unwrap_or("")),
    );

    let bounds = Bounds::centered(None, size(px(420.), px(620.)), cx);
    let ipc_tx = tx.clone();
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions { title: Some("Verify you're human".into()), ..Default::default() }),
            ..Default::default()
        },
        move |window, cx| {
            let webview = wry::WebViewBuilder::new()
                .with_url("https://discord.com/login/captcha")
                .with_initialization_script(script)
                .with_bounds(wry::Rect {
                    position: wry::dpi::LogicalPosition::new(0.0, 0.0).into(),
                    size: wry::dpi::LogicalSize::new(420.0, 620.0).into(),
                })
                .with_ipc_handler(move |req| {
                    let body = req.body().trim().to_string();
                    let _ = ipc_tx.send((!body.is_empty()).then_some(body));
                })
                .build_as_child(window)
                .ok();
            if webview.is_none() {
                let _ = tx.send(None);
            }
            cx.new(|_| CaptchaView { _webview: webview })
        },
    );
    let Ok(handle) = opened else {
        on_done(None, cx);
        return;
    };
    let rqtoken = captcha.rqtoken.clone();
    let session_id = captcha.session_id.clone();
    cx.spawn(async move |cx| {
        let token = rx.recv().await.flatten();
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        let answer = token.map(|key| CaptchaAnswer { key, rqtoken, session_id });
        let _ = cx.update(|cx| on_done(answer, cx));
    })
    .detach();
}

#[cfg(not(windows))]
pub fn solve(cx: &mut App, _captcha: Captcha, on_done: impl FnOnce(Option<CaptchaAnswer>, &mut App) + 'static) {
    on_done(None, cx);
}
