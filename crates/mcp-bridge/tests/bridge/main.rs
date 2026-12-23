//! A release build has no way to trust a bridge that is not signed.
#![cfg(debug_assertions)]

#[cfg(test)]
mod copying;
#[cfg(test)]
mod limits;
#[cfg(test)]
mod programs;
#[cfg(test)]
mod refusals;
#[cfg(test)]
mod scripts;
#[cfg(test)]
mod support;
