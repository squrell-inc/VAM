use thiserror::Error;

#[derive(Debug, Error)]
pub enum VamInferenceError {
    #[error("Model not found in catalog: {model_name}")]
    ModelNotFound { model_name: String },

    #[error("Provider '{provider}' error: {details}")]
    ProviderError { provider: String, details: String },

    /// The run is at its money limit; `message` is the text shared with the guest.
    #[error("{message}")]
    BudgetExceeded { message: String },

    #[error("Invalid request: {reason}")]
    InvalidRequest { reason: String },

    #[error("Connection closed prematurely")]
    ConnectionClosed,

    #[error("Serialization error: {0}")]
    Serialization(String),

    #[error("Internal system error: {0}")]
    Internal(String),

    #[error("Secret not found: {key}")]
    SecretNotFound { key: String },

    #[error("Rate limited by provider '{provider}'")]
    RateLimited { provider: String },
}
