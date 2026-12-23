#![forbid(unsafe_code)]
//! Preallocated single-producer/single-consumer ring between the device
//! callback and the capture worker (ADR-0009, ADR-0028).
//!
//! The callback writes one *record* per invocation: a four-word header (sample
//! count, cumulative lost frames, capture time) followed by the samples. A
//! record is written completely or not at all, and becomes visible with one
//! release store of the head cursor. Writing uses only plain atomic loads and
//! stores: no lock, no allocation, no system call, no unbounded loop.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

const HEADER_WORDS: u32 = 4;

/// Atomic word the ring is built from; loom supplies its own for the model.
pub trait Word: Send + Sync {
    fn new(value: u32) -> Self;
    fn load(&self, order: Ordering) -> u32;
    fn store(&self, value: u32, order: Ordering);
}

impl Word for AtomicU32 {
    fn new(value: u32) -> Self {
        Self::new(value)
    }
    fn load(&self, order: Ordering) -> u32 {
        self.load(order)
    }
    fn store(&self, value: u32, order: Ordering) {
        self.store(value, order);
    }
}

struct Ring<W> {
    /// Power-of-two number of words, so wrapping cursors stay consistent.
    slots: Box<[W]>,
    mask: u32,
    /// Words ever written; stored only by the producer.
    head: W,
    /// Words ever consumed; stored only by the consumer.
    tail: W,
    /// Frames ever rejected; stored only by the producer.
    lost_frames: W,
}

impl<W: Word> Ring<W> {
    fn slot(&self, cursor: u32) -> Option<&W> {
        usize::try_from(cursor & self.mask)
            .ok()
            .and_then(|index| self.slots.get(index))
    }
}

/// One callback's worth of audio, without its samples.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record {
    /// Capture time of the first frame in nanoseconds on the shared clock.
    pub timestamp_nanos: u64,
    /// Frames the ring had rejected in total when this record was written.
    pub lost_frames: u32,
}

/// Callback side. Not `Clone`: one producer per ring.
pub struct Producer<W = AtomicU32>(Arc<Ring<W>>);

/// Worker side. Not `Clone`: one consumer per ring.
pub struct Consumer<W = AtomicU32>(Arc<Ring<W>>);

/// Creates a ring for at least `minimum_words` 32-bit words, or `None` when
/// that is zero or unreasonably large.
pub fn ring<W: Word>(minimum_words: u32) -> Option<(Producer<W>, Consumer<W>)> {
    if minimum_words == 0 || minimum_words > 1 << 28 {
        return None;
    }
    let words = minimum_words.checked_next_power_of_two()?;
    let ring = Arc::new(Ring {
        slots: (0..words).map(|_| W::new(0)).collect(),
        mask: words.checked_sub(1)?,
        head: W::new(0),
        tail: W::new(0),
        lost_frames: W::new(0),
    });
    Some((Producer(Arc::clone(&ring)), Consumer(ring)))
}

impl<W: Word> Producer<W> {
    /// Writes one record, or counts its `frames` as lost when it does not fit.
    /// Real-time safe.
    pub fn push(
        &mut self,
        timestamp_nanos: u64,
        frames: u32,
        samples: impl ExactSizeIterator<Item = f32>,
    ) -> bool {
        let ring = &*self.0;
        let head = ring.head.load(Ordering::Relaxed);
        let used = head.wrapping_sub(ring.tail.load(Ordering::Acquire));
        let free = ring.mask.wrapping_add(1).saturating_sub(used);
        let count = u32::try_from(samples.len()).unwrap_or(u32::MAX);
        let lost = ring.lost_frames.load(Ordering::Relaxed);
        if count.saturating_add(HEADER_WORDS) > free {
            ring.lost_frames
                .store(lost.wrapping_add(frames), Ordering::Release);
            return false;
        }
        let header = [
            count,
            lost,
            (timestamp_nanos & u64::from(u32::MAX)) as u32,
            (timestamp_nanos >> 32) as u32,
        ];
        let words = header.into_iter().chain(samples.map(f32::to_bits));
        let mut cursor = head;
        for word in words {
            if let Some(slot) = ring.slot(cursor) {
                slot.store(word, Ordering::Relaxed);
            }
            cursor = cursor.wrapping_add(1);
        }
        ring.head.store(cursor, Ordering::Release);
        true
    }
}

impl<W: Word> Consumer<W> {
    /// Takes the oldest record and replaces `samples` with its samples.
    pub fn pop(&mut self, samples: &mut Vec<f32>) -> Option<Record> {
        let ring = &*self.0;
        let tail = ring.tail.load(Ordering::Relaxed);
        if ring.head.load(Ordering::Acquire) == tail {
            return None;
        }
        let word = |offset: u32| {
            ring.slot(tail.wrapping_add(offset))
                .map_or(0, |slot| slot.load(Ordering::Relaxed))
        };
        let count = word(0);
        let record = Record {
            lost_frames: word(1),
            timestamp_nanos: u64::from(word(2)) | (u64::from(word(3)) << 32),
        };
        samples.clear();
        samples
            .extend((0..count).map(|index| f32::from_bits(word(HEADER_WORDS.wrapping_add(index)))));
        ring.tail.store(
            tail.wrapping_add(HEADER_WORDS).wrapping_add(count),
            Ordering::Release,
        );
        Some(record)
    }

    /// Frames the ring rejected in total, including after the last record.
    pub fn lost_frames(&self) -> u32 {
        self.0.lost_frames.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn std_ring(words: u32) -> (Producer, Consumer) {
        ring(words).unwrap()
    }

    fn push(producer: &mut Producer, time: u64, samples: &[f32]) -> bool {
        producer.push(
            time,
            u32::try_from(samples.len()).unwrap(),
            samples.iter().copied(),
        )
    }

    #[test]
    fn rejects_unusable_capacities() {
        assert!(ring::<AtomicU32>(0).is_none());
        assert!(ring::<AtomicU32>(u32::MAX).is_none());
    }

    #[test]
    fn records_keep_order_time_and_samples() {
        let (mut producer, mut consumer) = std_ring(32);
        assert!(push(&mut producer, u64::MAX - 1, &[0.5, -0.5]));
        assert!(push(&mut producer, 7, &[]));
        assert!(push(&mut producer, 8, &[1.0]));
        let mut samples = Vec::new();
        let first = consumer.pop(&mut samples).unwrap();
        assert_eq!(first.timestamp_nanos, u64::MAX - 1);
        assert_eq!(samples, [0.5, -0.5]);
        assert_eq!(consumer.pop(&mut samples).unwrap().timestamp_nanos, 7);
        assert!(samples.is_empty());
        assert_eq!(consumer.pop(&mut samples).unwrap().timestamp_nanos, 8);
        assert_eq!(samples, [1.0]);
        assert_eq!(consumer.pop(&mut samples), None);
    }

    #[test]
    fn a_full_ring_rejects_whole_records_and_counts_them() {
        let (mut producer, mut consumer) = std_ring(16);
        assert!(push(&mut producer, 1, &[1.0; 8]));
        assert!(!push(&mut producer, 2, &[2.0; 3]));
        assert!(!push(&mut producer, 3, &[2.0; 5]));
        assert_eq!(consumer.lost_frames(), 8);
        let mut samples = Vec::new();
        assert_eq!(consumer.pop(&mut samples).unwrap().lost_frames, 0);
        assert_eq!(samples, [1.0; 8]);
        assert!(push(&mut producer, 4, &[4.0]));
        assert_eq!(consumer.pop(&mut samples).unwrap().lost_frames, 8);
        assert_eq!(samples, [4.0]);
    }

    #[test]
    fn a_record_larger_than_the_ring_is_lost_not_split() {
        let (mut producer, mut consumer) = std_ring(16);
        assert!(!push(&mut producer, 1, &[0.0; 13]));
        assert!(push(&mut producer, 1, &[0.0; 12]));
        assert!(consumer.pop(&mut Vec::new()).is_some());
    }

    #[test]
    fn wrapping_around_many_times_preserves_every_sample() {
        let (mut producer, mut consumer) = std_ring(16);
        let mut samples = Vec::new();
        for round in 0_u16..1000 {
            let value = f32::from(round);
            assert!(push(
                &mut producer,
                u64::from(round),
                &[value, value + 0.5, value]
            ));
            let record = consumer.pop(&mut samples).unwrap();
            assert_eq!(record.timestamp_nanos, u64::from(round));
            assert_eq!(samples, [value, value + 0.5, value]);
        }
    }

    #[test]
    fn concurrent_producer_and_consumer_lose_nothing_unreported() {
        const ROUNDS: u32 = 20_000;
        let (mut producer, mut consumer) = std_ring(64);
        let thread = std::thread::spawn(move || {
            for round in 0..ROUNDS {
                let value = f32::from_bits(round);
                producer.push(u64::from(round), 5, [value; 5].into_iter());
            }
        });
        let mut samples = Vec::new();
        let mut received = 0_u32;
        let mut last = None;
        loop {
            let finished = thread.is_finished();
            while let Some(record) = consumer.pop(&mut samples) {
                let round = u32::try_from(record.timestamp_nanos).unwrap();
                assert!(last.is_none_or(|last| round > last));
                assert_eq!(samples.len(), 5);
                assert!(samples.iter().all(|sample| sample.to_bits() == round));
                last = Some(round);
                received += 1;
            }
            if finished {
                break;
            }
        }
        thread.join().unwrap();
        assert_eq!(received + consumer.lost_frames() / 5, ROUNDS);
    }
}

/// Exhaustive interleaving check of the production ring code with loom.
#[cfg(test)]
mod loom_tests {
    use super::*;

    impl Word for loom::sync::atomic::AtomicU32 {
        fn new(value: u32) -> Self {
            Self::new(value)
        }
        fn load(&self, order: Ordering) -> u32 {
            self.load(order)
        }
        fn store(&self, value: u32, order: Ordering) {
            self.store(value, order);
        }
    }

    #[test]
    fn records_are_never_torn_reordered_or_lost_silently() {
        loom::model(|| {
            // Room for one record of one sample plus three spare words, so
            // the second push may be rejected and the cursor wraps.
            let (mut producer, mut consumer) = ring::<loom::sync::atomic::AtomicU32>(8).unwrap();
            let thread = loom::thread::spawn(move || {
                producer.push(1, 1, [1.0_f32].into_iter());
                producer.push(2, 1, [2.0_f32].into_iter());
            });
            let mut samples = Vec::new();
            let mut received = Vec::new();
            let mut take = |consumer: &mut Consumer<_>| {
                if let Some(record) = consumer.pop(&mut samples) {
                    let expected = if record.timestamp_nanos == 1 {
                        1.0
                    } else {
                        2.0
                    };
                    assert_eq!(samples, [expected]);
                    received.push(record.timestamp_nanos);
                }
            };
            take(&mut consumer);
            thread.join().unwrap();
            take(&mut consumer);
            take(&mut consumer);
            assert!(received == [1, 2] || received == [1]);
            let lost = usize::try_from(consumer.lost_frames()).unwrap();
            assert_eq!(received.len() + lost, 2);
        });
    }
}
