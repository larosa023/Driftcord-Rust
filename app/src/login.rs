//! Login screen: email/password with 2FA, or scan a QR code with the phone app.

use crate::input::{Submitted, TextInput};
use crate::runtime;
use crate::theme::{c, tokens};
use crate::ui;
use dc_core::auth::{self, LoginStep, MfaChallenge, MfaKind, QrEvent};
use dc_core::rest::Rest;
use gpui::{div, prelude::*, px, Context, Entity, EventEmitter, Focusable, FontWeight, SharedString, Task, Window};

pub struct LoggedIn(pub String);

enum Stage {
    Credentials,
    Mfa(MfaChallenge),
}

enum Qr {
    Loading,
    Code(String),
    Scanned { username: String },
    Failed(String),
}

pub struct LoginView {
    rest: Rest,
    email: Entity<TextInput>,
    password: Entity<TextInput>,
    code: Entity<TextInput>,
    stage: Stage,
    busy: bool,
    error: Option<SharedString>,
    qr: Qr,
    _qr_task: Option<Task<()>>,
    _subs: Vec<gpui::Subscription>,
}

impl EventEmitter<LoggedIn> for LoginView {}

impl LoginView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let props = dc_core::identity::SuperProperties::desktop(dc_core::identity::FALLBACK_BUILD_NUMBER, "en-US");
        let rest = Rest::new(props);
        let email = cx.new(|cx| TextInput::new(cx, "Email or phone number"));
        let password = cx.new(|cx| TextInput::new(cx, "Password").masked());
        let code = cx.new(|cx| TextInput::new(cx, "6-digit code or backup code"));
        let subs = vec![
            cx.subscribe(&email, |this, _, _: &Submitted, cx| this.submit_credentials(cx)),
            cx.subscribe(&password, |this, _, _: &Submitted, cx| this.submit_credentials(cx)),
            cx.subscribe(&code, |this, _, _: &Submitted, cx| this.submit_code(cx)),
        ];
        window.focus(&email.read(cx).focus_handle(cx));
        let mut this = Self {
            rest,
            email,
            password,
            code,
            stage: Stage::Credentials,
            busy: false,
            error: None,
            qr: Qr::Loading,
            _qr_task: None,
            _subs: subs,
        };
        this.start_qr(cx);
        this
    }

    fn start_qr(&mut self, cx: &mut Context<Self>) {
        self.qr = Qr::Loading;
        let rest = self.rest.clone();
        let mut rx = {
            let _guard = runtime::handle().enter();
            auth::qr_login(rest)
        };
        self._qr_task = Some(cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.recv().await {
                let restart = matches!(ev, QrEvent::Expired);
                let ok = this
                    .update(cx, |this, cx| {
                        match ev {
                            QrEvent::Code(url) => this.qr = Qr::Code(url),
                            QrEvent::Scanned { username, .. } => this.qr = Qr::Scanned { username },
                            QrEvent::Done { token } => this.finish(token, cx),
                            QrEvent::Expired => {}
                            QrEvent::Failed(e) => this.qr = Qr::Failed(e),
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !ok {
                    return;
                }
                if restart {
                    let _ = this.update(cx, |this, cx| this.start_qr(cx));
                    return;
                }
            }
        }));
    }

    fn finish(&mut self, token: String, cx: &mut Context<Self>) {
        if let Err(e) = auth::save_token(&token) {
            tracing::warn!("couldn't save token: {e}");
        }
        cx.emit(LoggedIn(token));
    }

    fn handle_step(&mut self, step: LoginStep, cx: &mut Context<Self>) {
        self.busy = false;
        match step {
            LoginStep::Done { token } => self.finish(token, cx),
            LoginStep::NeedsMfa(m) => {
                self.error = None;
                self.stage = Stage::Mfa(m);
            }
            LoginStep::NeedsCaptcha(captcha) => {
                self.error = Some("Complete the captcha in the window that opened.".into());
                self.busy = true;
                let this = cx.entity().downgrade();
                crate::captcha::solve(cx, captcha, move |answer, cx| {
                    let _ = this.update(cx, |this, cx| match answer {
                        Some(a) => this.retry_with_captcha(a, cx),
                        None => {
                            this.busy = false;
                            this.error = Some("Captcha wasn't completed. Try again, or scan the QR code with your phone.".into());
                            cx.notify();
                        }
                    });
                });
            }
            LoginStep::VerifyNewLocation => {
                self.error = Some("Discord emailed you to confirm this new login location. Approve it, then log in again.".into());
            }
            LoginStep::Failed(msg) => self.error = Some(msg.into()),
        }
        cx.notify();
    }

    fn submit_credentials(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let login = self.email.read(cx).text();
        let password = self.password.read(cx).text();
        if login.is_empty() || password.is_empty() {
            self.error = Some("Enter your email and password.".into());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let rest = self.rest.clone();
        cx.spawn(async move |this, cx| {
            let step = runtime::spawn(async move { auth::login_password(&rest, &login, &password, None).await }).await;
            let _ = this.update(cx, |this, cx| this.handle_step(step, cx));
        })
        .detach();
    }

    fn retry_with_captcha(&mut self, answer: auth::CaptchaAnswer, cx: &mut Context<Self>) {
        let login = self.email.read(cx).text();
        let password = self.password.read(cx).text();
        let rest = self.rest.clone();
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let step = runtime::spawn(async move { auth::login_password(&rest, &login, &password, Some(answer)).await }).await;
            let _ = this.update(cx, |this, cx| this.handle_step(step, cx));
        })
        .detach();
    }

    fn submit_code(&mut self, cx: &mut Context<Self>) {
        let Stage::Mfa(m) = &self.stage else { return };
        if self.busy {
            return;
        }
        let code = self.code.read(cx).text();
        let kind = if code.trim().len() > 6 && m.backup { MfaKind::Backup } else { MfaKind::Totp };
        let ticket = m.ticket.clone();
        let rest = self.rest.clone();
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let step = runtime::spawn(async move { auth::submit_mfa(&rest, kind, &ticket, &code).await }).await;
            let _ = this.update(cx, |this, cx| this.handle_step(step, cx));
        })
        .detach();
    }

    fn send_sms(&mut self, cx: &mut Context<Self>) {
        let Stage::Mfa(m) = &self.stage else { return };
        let ticket = m.ticket.clone();
        let rest = self.rest.clone();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(async move { auth::send_mfa_sms(&rest, &ticket).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.error = Some(match r {
                    Ok(()) => "Code sent by text.".into(),
                    Err(e) => format!("Couldn't send the text: {e}").into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn render_qr(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let body = match &self.qr {
            Qr::Code(url) => ui::qr_code(url, 180.0).into_any_element(),
            Qr::Loading => div().text_color(c(t.muted)).child("Getting a code…").into_any_element(),
            Qr::Scanned { username } => div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(div().text_color(c(t.header)).font_weight(FontWeight::SEMIBOLD).child(format!("Hi, {username}!")))
                .child(div().text_color(c(t.muted)).text_sm().child("Tap “Log in” on your phone."))
                .into_any_element(),
            Qr::Failed(e) => div().text_color(c(t.danger)).text_sm().child(format!("QR login unavailable: {e}")).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .w(px(220.))
            .child(div().size(px(200.)).flex().items_center().justify_center().bg(gpui::white()).rounded_md().child(body))
            .child(div().text_color(c(t.header)).font_weight(FontWeight::SEMIBOLD).child("Log in with QR code"))
            .child(
                div()
                    .text_sm()
                    .text_color(c(t.muted))
                    .text_center()
                    .child("Open Discord on your phone, go to You → Scan QR code."),
            )
    }
}

impl Render for LoginView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let form = match &self.stage {
            Stage::Credentials => div()
                .flex()
                .flex_col()
                .gap_2()
                .w(px(360.))
                .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(c(t.header)).child("Welcome back!"))
                .child(div().text_color(c(t.muted)).mb_3().child("Log in to Driftcord."))
                .child(ui::label("EMAIL OR PHONE NUMBER", cx))
                .child(ui::field(self.email.clone(), cx))
                .child(ui::label("PASSWORD", cx))
                .child(ui::field(self.password.clone(), cx))
                .child(ui::button("login", if self.busy { "Logging in…" } else { "Log In" }, cx).mt_3().on_click(
                    cx.listener(|this, _, _, cx| this.submit_credentials(cx)),
                ))
                .into_any_element(),
            Stage::Mfa(m) => {
                let sms = m.sms;
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .w(px(360.))
                    .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(c(t.header)).child("Two-factor authentication"))
                    .child(div().text_color(c(t.muted)).mb_3().child("Enter the code from your authenticator app."))
                    .child(ui::field(self.code.clone(), cx))
                    .child(ui::button("verify", if self.busy { "Checking…" } else { "Verify" }, cx).mt_2().on_click(
                        cx.listener(|this, _, _, cx| this.submit_code(cx)),
                    ))
                    .when(sms, |d| {
                        d.child(ui::link_button("sms", "Text me a code instead", cx).on_click(cx.listener(|this, _, _, cx| this.send_sms(cx))))
                    })
                    .child(ui::link_button("back", "Back", cx).on_click(cx.listener(|this, _, _, cx| {
                        this.stage = Stage::Credentials;
                        this.error = None;
                        cx.notify();
                    })))
                    .into_any_element()
            }
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(c(t.rail))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_8()
                    .rounded_lg()
                    .bg(c(t.chat))
                    .shadow_lg()
                    .child(div().flex().gap_8().items_center().child(form).child(div().w(px(1.)).h(px(260.)).bg(c(t.border))).child(self.render_qr(cx)))
                    .children(self.error.clone().map(|e| div().text_sm().text_color(c(t.danger)).child(e))),
            )
    }
}
