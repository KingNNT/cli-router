//! PricingSource — where model prices come from (LiteLLM's JSON today).

use crate::application::errors::ApplicationError;
use crate::domain::entities::ModelPricing;

pub trait PricingSource: Send + Sync {
    fn fetch_all(&self) -> Result<Vec<ModelPricing>, ApplicationError>;
}
