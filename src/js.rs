//! JavaScript rule runtime.
//!
//! With the `js` feature (enabled by default) rules run in an embedded
//! QuickJS sandbox. Without it every JavaScript-dependent operation returns an
//! explicit [`Error::UnsupportedRule`] instead of silently degrading.

#[cfg(feature = "js")]
include!("js_quickjs.rs");

#[cfg(not(feature = "js"))]
include!("js_disabled.rs");
