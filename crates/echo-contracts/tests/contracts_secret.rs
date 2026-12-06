//! T0: a secret implements neither `Debug` nor `Display`, so formatting one does not compile.
//!
//! The probe asks the compiler at the type level: `Probe<T>`'s inherent constant exists only where
//! `T` implements the trait, and the blanket trait's `false` answers everywhere else.
use echo_contracts::secret::Secret;
use std::fmt::{Debug, Display};
use std::marker::PhantomData;

struct Probe<T>(PhantomData<T>);

trait Lacks {
    const DEBUG: bool = false;
    const DISPLAY: bool = false;
}

impl<T> Lacks for Probe<T> {}

impl<T: Debug> Probe<T> {
    const DEBUG: bool = true;
}

impl<T: Display> Probe<T> {
    const DISPLAY: bool = true;
}

#[test]
fn secret_has_no_formatting_traits() {
    // The probe sees the traits of a plain string, so its answer for a secret means something.
    assert_eq!([Probe::<String>::DEBUG, Probe::<String>::DISPLAY], [true, true]);
    assert_eq!(
        [Probe::<Secret<String>>::DEBUG, Probe::<Secret<String>>::DISPLAY],
        [false, false]
    );
}
