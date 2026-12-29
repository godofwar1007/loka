use std::fmt;

use serde_json::Value;

pub mod auth;
pub mod bridge;
pub mod dpop;
pub mod provider_map;
pub mod ws;

#[derive(Debug)]
pub enum T3Error {
    NetworkUnreachable(String),
    AuthExpired(String),
    AuthRevoked(String),
    ProtocolMismatch { expected: String, actual: String },
    RpcError { tag: String, message: String, raw: Option<Value> },
    StreamClosed(String),
    Crypto(String),
    Storage(String),
    InvalidUrl(String),
    Serialization(String),
    Timeout(String),
}

impl T3Error {
    pub fn is_auth_error(&self) -> bool {
        matches!(self, Self::AuthExpired(_) | Self::AuthRevoked(_))
    }

    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::NetworkUnreachable(_) | Self::StreamClosed(_) | Self::Timeout(_)
        )
    }
}

impl fmt::Display for T3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NetworkUnreachable(msg) => write!(f, "t3 network unreachable: {msg}"),
            Self::AuthExpired(msg) => write!(f, "t3 auth expired: {msg}"),
            Self::AuthRevoked(msg) => write!(f, "t3 auth revoked: {msg}"),
            Self::ProtocolMismatch { expected, actual } => {
                write!(f, "t3 protocol mismatch: expected {expected}, got {actual}")
            }
            Self::RpcError { tag, message, .. } => write!(f, "t3 rpc error ({tag}): {message}"),
            Self::StreamClosed(msg) => write!(f, "t3 stream closed: {msg}"),
            Self::Crypto(msg) => write!(f, "t3 crypto error: {msg}"),
            Self::Storage(msg) => write!(f, "t3 secret storage error: {msg}"),
            Self::InvalidUrl(msg) => write!(f, "t3 invalid url: {msg}"),
            Self::Serialization(msg) => write!(f, "t3 serialization error: {msg}"),
            Self::Timeout(msg) => write!(f, "t3 timeout: {msg}"),
        }
    }
}

impl std::error::Error for T3Error {}
