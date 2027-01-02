//! Thin re-export facade over `smith_scalar::work`, keeping the compiler's
//! thread-local step and comparison counters shared across workspace crates
//! while preserving `smith::work`'s public API.

pub use smith_scalar::work::{
    Compared, Looked, alloc_steps, compared, looked, proofs, steps, trait_searches,
};

#[allow(unused_imports)]
pub(crate) use smith_scalar::work::{
    alloc_step, gone_through, instance, item, moved, proof, step, trait_search,
};
