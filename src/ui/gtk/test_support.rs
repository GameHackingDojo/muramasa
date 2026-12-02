//! One GTK thread for every widget test.
//!
//! GTK may only be touched from the thread that called `gtk::init`, while the
//! test harness runs each test on its own thread. Everything that builds or
//! inspects widgets therefore goes through [`run_gtk`], which funnels the body
//! onto a single initialised thread and serialises it.

#[cfg(test)]
pub(crate) use kutility::gtk::run_gtk;
