use thiserror::Error;

#[derive(Debug, Error)]
pub enum FixError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("csv: {0}")]
    Csv(#[from] csv::Error),
    #[error("zip: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("config: {0}")]
    Config(String),
    #[error("time: {0}")]
    Time(#[from] jiff::Error),
    #[error("fix `{fix}`: assumption violated: {detail}")]
    AssumptionViolated { fix: String, detail: String },
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, FixError>;
