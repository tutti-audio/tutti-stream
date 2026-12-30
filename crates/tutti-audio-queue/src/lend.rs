//! A value that is lent to one reader at a time and comes back when the reader is dropped.

use core::ops::{Deref, DerefMut};
use rtrb::{Consumer, Producer, RingBuffer};

/// Keeps a value, or waits for it to come back from a [`Loan`].
///
/// The value comes back on a ring of one place, so a reader dropped on any thread neither waits
/// nor allocates to give it back.
#[derive(Debug)]
pub(crate) struct Lender<T> {
    kept: Option<T>,
    /// Where the value of the last loan arrives.
    returning: Option<Consumer<T>>,
}

impl<T> Lender<T> {
    pub(crate) fn new(value: T) -> Self {
        Self {
            kept: Some(value),
            returning: None,
        }
    }

    /// Lends the value until the loan is dropped; `None` while a previous loan is alive. It
    /// allocates.
    pub(crate) fn lend(&mut self) -> Option<Loan<T>> {
        let value = match self.kept.take() {
            Some(value) => value,
            None => self.returning.as_mut()?.pop().ok()?,
        };
        let (back, returning) = RingBuffer::new(1);
        self.returning = Some(returning);
        Some(Loan {
            value: Some(value),
            back,
        })
    }
}

/// A value taken from a [`Lender`], which it returns to when dropped.
#[derive(Debug)]
pub(crate) struct Loan<T> {
    value: Option<T>,
    back: Producer<T>,
}

impl<T> Deref for Loan<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
            .as_ref()
            .expect("a loan holds its value until it is dropped")
    }
}

impl<T> DerefMut for Loan<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.value
            .as_mut()
            .expect("a loan holds its value until it is dropped")
    }
}

impl<T> Drop for Loan<T> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            // The ring has one place and this is its one push.
            let _full = self.back.push(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_value_is_lent_once_and_again_after_it_is_back() {
        let mut lender = Lender::new(1);
        let mut loan = lender.lend().expect("it is here");
        assert!(lender.lend().is_none());
        *loan = 2;
        drop(loan);
        assert_eq!(*lender.lend().expect("it came back"), 2);
        assert_eq!(*lender.lend().expect("and again"), 2);
    }
}
