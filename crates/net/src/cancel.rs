use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use crate::Error;

const RUN: u8 = 0;
const SUSPEND: u8 = 1;
const CANCEL: u8 = 2;

/// Общий флаг остановки; копии управляют одной и той же операцией.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicU8>);

impl Cancel {
    /// Отмена игроком: временные файлы удаляются.
    pub fn cancel(&self) {
        self.0.store(CANCEL, Ordering::SeqCst);
    }

    /// Закрытие программы: скачанное остаётся для докачки.
    pub fn suspend(&self) {
        let _ = self
            .0
            .compare_exchange(RUN, SUSPEND, Ordering::SeqCst, Ordering::SeqCst);
    }

    pub fn check(&self) -> Result<(), Error> {
        match self.0.load(Ordering::SeqCst) {
            CANCEL => Err(Error::Cancelled),
            SUSPEND => Err(Error::Suspended),
            _ => Ok(()),
        }
    }
}
