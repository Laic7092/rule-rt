//! JavaScript rule runtime.
//!
//! With the `js` feature (enabled by default) rules run in an embedded
//! QuickJS sandbox. Without it every JavaScript-dependent operation returns an
//! explicit [`Error::UnsupportedRule`] instead of silently degrading.

/// A shared DOM node passed into the JavaScript runtime without serializing
/// its HTML.
#[derive(Debug, Clone)]
pub struct JsElementHandle {
    pub doc: crate::dom::DocumentHandle,
    pub node: ego_tree::NodeId,
}

/// Response changes decided by `loginCheckJs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCheckResponse {
    pub body: String,
    pub url: Option<String>,
    pub status: Option<u16>,
}

#[cfg(feature = "js")]
include!("js_quickjs.rs");

#[cfg(not(feature = "js"))]
include!("js_disabled.rs");
