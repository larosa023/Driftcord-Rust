//! HTTP client GPUI uses to load avatars, icons, emoji and attachments.

use futures::future::BoxFuture;
use gpui::http_client::{self, http, AsyncBody, HttpClient, Response, Url};
use std::sync::Arc;

pub struct ImageHttp {
    client: reqwest::Client,
    agent: http::HeaderValue,
}

impl ImageHttp {
    pub fn new() -> Arc<Self> {
        let ua = dc_core::identity::user_agent();
        Arc::new(Self {
            client: reqwest::Client::builder().user_agent(ua.clone()).build().expect("http client"),
            agent: http::HeaderValue::from_str(&ua).expect("ascii user agent"),
        })
    }
}

impl HttpClient for ImageHttp {
    fn type_name(&self) -> &'static str {
        "ImageHttp"
    }

    fn user_agent(&self) -> Option<&http::HeaderValue> {
        Some(&self.agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, req: http::Request<AsyncBody>) -> BoxFuture<'static, http_client::Result<Response<AsyncBody>>> {
        let client = self.client.clone();
        let method = req.method().clone();
        let uri = req.uri().to_string();
        Box::pin(crate::runtime::spawn(async move {
            let method = reqwest::Method::from_bytes(method.as_str().as_bytes())?;
            let resp = client.request(method, &uri).send().await?;
            let status = resp.status().as_u16();
            let bytes = resp.bytes().await?;
            let out = Response::builder().status(status).body(AsyncBody::from(bytes.to_vec()))?;
            Ok(out)
        }))
    }
}
