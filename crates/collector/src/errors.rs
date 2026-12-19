use shared::application::errors::ApplicationError;

#[derive(thiserror::Error, Debug)]
pub enum FrameworkError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("config: {0}")]
    Config(String),

    #[error(transparent)]
    Application(#[from] ApplicationError),
}
