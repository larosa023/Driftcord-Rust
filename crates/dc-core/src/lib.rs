//! Discord protocol core for Driftcord-Rust.

pub mod auth;
pub mod commands;
pub mod gateway;
pub mod identity;
pub mod model;
pub mod proto;
pub mod rest;
pub mod store;

pub use model::*;

use gateway::{GatewayEvent, GatewayHandle};
use identity::{SuperProperties, FALLBACK_BUILD_NUMBER};
use rest::Rest;
use store::Store;
use tokio::sync::mpsc;

/// Hook for anything that wants to see (and possibly drop) events before
/// they reach the store — plugins use this.
pub trait EventFilter: Send + Sync {
    /// Return `false` to drop the event.
    fn on_event(&self, name: &str, data: &mut serde_json::Value) -> bool;
}

/// A logged-in session: REST client, live state, and gateway handle.
#[derive(Clone)]
pub struct Client {
    pub rest: Rest,
    pub store: Store,
    pub gateway: GatewayHandle,
}

#[derive(Debug, Clone)]
pub enum ClientNotice {
    Reconnecting,
    /// Token was rejected (e.g. password changed). The app should log out.
    LoggedOut(String),
    /// Raw dispatch, for features that need events the store doesn't model
    /// (voice server info, stream events, etc.).
    Dispatch(String, serde_json::Value),
}

impl Client {
    /// Fetch the live build number, then connect.
    pub async fn start(
        token: String,
        locale: &str,
        filter: Option<std::sync::Arc<dyn EventFilter>>,
    ) -> (Self, mpsc::UnboundedReceiver<ClientNotice>) {
        let probe = reqwest::Client::new();
        let build = tokio::time::timeout(std::time::Duration::from_secs(3), identity::fetch_build_number(&probe))
            .await
            .ok()
            .flatten()
            .unwrap_or(FALLBACK_BUILD_NUMBER);
        let props = SuperProperties::desktop(build, locale);
        let rest = Rest::new(props.clone());
        rest.set_token(Some(token.clone()));
        let store = Store::default();
        let (gateway, mut events) = gateway::connect(token, props);
        let (tx, rx) = mpsc::unbounded_channel();
        let st = store.clone();
        tokio::spawn(async move {
            while let Some(ev) = events.recv().await {
                match ev {
                    GatewayEvent::Dispatch { name, mut data } => {
                        if let Some(f) = &filter {
                            if !f.on_event(&name, &mut data) {
                                continue;
                            }
                        }
                        st.apply(&name, &data);
                        let _ = tx.send(ClientNotice::Dispatch(name, data));
                    }
                    GatewayEvent::Reconnecting => {
                        let _ = tx.send(ClientNotice::Reconnecting);
                    }
                    GatewayEvent::Fatal { code, reason } => {
                        let _ = tx.send(ClientNotice::LoggedOut(format!("{code} {reason}")));
                        break;
                    }
                }
            }
        });
        (Self { rest, store, gateway }, rx)
    }
}
