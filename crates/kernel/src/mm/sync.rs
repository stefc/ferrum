//! IRQ-sicherer Spinlock für die Speicherverwaltung (`#![no_std]`).
//!
//! Auf Bare-Metal `x86_64` speichert der Lock vor dem Sperren das `RFLAGS.IF`-Bit
//! und deaktiviert Interrupts (`cli`), damit spätere Timer-/IRQ-Handler (M5) keinen
//! Deadlock gegen den laufenden Allocator auslösen können. Beim `Drop` des Guards
//! wird der ursprüngliche Interrupt-Zustand exakt wiederhergestellt.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

/// Minimaler IRQ-sicherer Spinlock für Ring-0-Single-/Früh-SMP-Betrieb.
pub struct IrqSpinLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// SAFETY: `IrqSpinLock` gewährt exklusiven Zugriff über atomares `compare_exchange`.
unsafe impl<T: Send> Send for IrqSpinLock<T> {}
unsafe impl<T: Send> Sync for IrqSpinLock<T> {}

impl<T> IrqSpinLock<T> {
    /// Erzeugt einen ungesperrten Spinlock mit `value`.
    pub const fn new(value: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(value),
        }
    }

    /// Sperrt den Mutex, deaktiviert lokal Interrupts und gibt einen RAII-Guard zurück.
    #[inline]
    pub fn lock(&self) -> IrqSpinGuard<'_, T> {
        let saved_if = save_and_disable_irq();
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        IrqSpinGuard {
            lock: self,
            saved_if,
        }
    }

    /// Versucht nicht-blockierend zu sperren (nützlich in Crash-/Diagnosepfaden).
    #[inline]
    #[allow(dead_code)]
    pub fn try_lock(&self) -> Option<IrqSpinGuard<'_, T>> {
        let saved_if = save_and_disable_irq();
        if self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            Some(IrqSpinGuard {
                lock: self,
                saved_if,
            })
        } else {
            restore_irq(saved_if);
            None
        }
    }
}

/// RAII-Guard für [`IrqSpinLock`].
pub struct IrqSpinGuard<'a, T> {
    lock: &'a IrqSpinLock<T>,
    saved_if: bool,
}

impl<T> Deref for IrqSpinGuard<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &Self::Target {
        // SAFETY: `self` hält exklusiv `lock.locked == true`.
        unsafe { &*self.lock.data.get() }
    }
}

impl<T> DerefMut for IrqSpinGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: `self` hält exklusiv `lock.locked == true`.
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T> Drop for IrqSpinGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
        restore_irq(self.saved_if);
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
fn save_and_disable_irq() -> bool {
    let rflags: u64;
    unsafe {
        core::arch::asm!(
            "pushfq",
            "pop {0}",
            "cli",
            out(reg) rflags,
            options(nomem, preserves_flags)
        );
    }
    (rflags & (1 << 9)) != 0
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
fn restore_irq(was_enabled: bool) {
    if was_enabled {
        unsafe {
            core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
        }
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[inline]
fn save_and_disable_irq() -> bool {
    false
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[inline]
fn restore_irq(_was_enabled: bool) {}
