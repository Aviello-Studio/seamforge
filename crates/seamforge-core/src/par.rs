#[cfg(feature = "parallel")]
pub(crate) mod prelude {
    pub use rayon::prelude::*;
}

#[cfg(not(feature = "parallel"))]
pub(crate) use seq as prelude;

#[cfg(all(test, feature = "parallel"))]
pub(crate) fn current_num_threads() -> usize {
    rayon::current_num_threads()
}

#[cfg(all(test, not(feature = "parallel")))]
pub(crate) fn current_num_threads() -> usize {
    1
}

#[cfg(any(not(feature = "parallel"), test))]
pub(crate) mod seq {
    pub struct MapInit<I, T, F> {
        iter: I,
        state: T,
        f: F,
    }

    impl<I, T, B, F> Iterator for MapInit<I, T, F>
    where
        I: Iterator,
        F: FnMut(&mut T, I::Item) -> B,
    {
        type Item = B;

        #[inline]
        fn next(&mut self) -> Option<B> {
            let item = self.iter.next()?;
            Some((self.f)(&mut self.state, item))
        }

        #[inline]
        fn size_hint(&self) -> (usize, Option<usize>) {
            self.iter.size_hint()
        }
    }

    pub struct SeqParIter<I>(I);

    impl<I: Iterator> SeqParIter<I> {
        #[inline]
        pub fn map<B, F>(self, f: F) -> SeqParIter<std::iter::Map<I, F>>
        where
            F: FnMut(I::Item) -> B,
        {
            SeqParIter(self.0.map(f))
        }

        #[inline]
        pub fn flat_map_iter<U, F>(self, f: F) -> SeqParIter<std::iter::FlatMap<I, U, F>>
        where
            U: IntoIterator,
            F: FnMut(I::Item) -> U,
        {
            SeqParIter(self.0.flat_map(f))
        }

        #[inline]
        pub fn map_init<T, Init, B, F>(self, init: Init, f: F) -> SeqParIter<MapInit<I, T, F>>
        where
            Init: Fn() -> T,
            F: FnMut(&mut T, I::Item) -> B,
        {
            SeqParIter(MapInit {
                iter: self.0,
                state: init(),
                f,
            })
        }

        #[inline]
        pub fn try_for_each<F, E>(mut self, mut op: F) -> Result<(), E>
        where
            F: FnMut(I::Item) -> Result<(), E>,
        {
            self.0.try_for_each(&mut op)
        }

        #[inline]
        pub fn for_each<F>(self, mut f: F)
        where
            F: FnMut(I::Item),
        {
            let Ok(()) = self.try_for_each(|item| {
                f(item);
                Ok::<(), std::convert::Infallible>(())
            });
        }

        #[inline]
        pub fn enumerate(self) -> SeqParIter<std::iter::Enumerate<I>> {
            SeqParIter(self.0.enumerate())
        }

        #[inline]
        pub fn collect<B: FromIterator<I::Item>>(self) -> B {
            self.0.collect()
        }
    }

    pub trait IntoParallelIterator: IntoIterator + Sized {
        #[inline]
        fn into_par_iter(self) -> SeqParIter<Self::IntoIter> {
            SeqParIter(self.into_iter())
        }
    }

    impl<T: IntoIterator> IntoParallelIterator for T {}

    pub trait IntoParallelRefIterator<'data> {
        type Item: 'data;
        type Iter: Iterator<Item = Self::Item>;

        fn par_iter(&'data self) -> SeqParIter<Self::Iter>;
    }

    impl<'data, T: 'data> IntoParallelRefIterator<'data> for [T] {
        type Item = &'data T;
        type Iter = std::slice::Iter<'data, T>;

        #[inline]
        fn par_iter(&'data self) -> SeqParIter<Self::Iter> {
            SeqParIter(self.iter())
        }
    }

    pub trait IntoParallelRefMutIterator<'data> {
        type Item: 'data;
        type Iter: Iterator<Item = Self::Item>;

        fn par_iter_mut(&'data mut self) -> SeqParIter<Self::Iter>;
    }

    impl<'data, T: 'data> IntoParallelRefMutIterator<'data> for [T] {
        type Item = &'data mut T;
        type Iter = std::slice::IterMut<'data, T>;

        #[inline]
        fn par_iter_mut(&'data mut self) -> SeqParIter<Self::Iter> {
            SeqParIter(self.iter_mut())
        }
    }

    pub trait ParallelSliceMut<T> {
        fn par_chunks_mut(&mut self, chunk_size: usize)
        -> SeqParIter<std::slice::ChunksMut<'_, T>>;
    }

    impl<T> ParallelSliceMut<T> for [T] {
        #[inline]
        fn par_chunks_mut(
            &mut self,
            chunk_size: usize,
        ) -> SeqParIter<std::slice::ChunksMut<'_, T>> {
            SeqParIter(self.chunks_mut(chunk_size))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::seq::*;
    use crate::error::AppError;

    #[test]
    fn seq_map_init_short_circuits_lazily_on_cancelled_error() {
        let items: Vec<usize> = (0..64).collect();
        let init_calls = std::cell::Cell::new(0usize);
        let mut step_calls = 0usize;

        let res: Result<Vec<usize>, AppError> = items
            .par_iter()
            .map_init(
                || {
                    init_calls.set(init_calls.get() + 1);
                    10usize
                },
                |state, &x| {
                    step_calls += 1;
                    if x == 3 {
                        return Err(AppError::Cancelled);
                    }
                    *state += 1;
                    Ok(x + *state)
                },
            )
            .collect();

        assert!(matches!(res, Err(AppError::Cancelled)));
        assert_eq!(init_calls.get(), 1);
        assert_eq!(
            step_calls, 4,
            "map_init must stop immediately on Err(AppError::Cancelled) without evaluating remaining items"
        );
    }

    #[test]
    fn seq_try_for_each_short_circuits_and_mut_combinators_preserve_order() {
        let arr = [10i32, 20, 30, 40, 50];
        let mut visited = 0usize;
        let res = arr.par_iter().try_for_each(|&v| {
            visited += 1;
            if v == 30 {
                Err(AppError::Cancelled)
            } else {
                Ok(())
            }
        });
        assert!(matches!(res, Err(AppError::Cancelled)));
        assert_eq!(visited, 3);

        let mut values: Vec<i32> = (0..4)
            .into_par_iter()
            .flat_map_iter(|i| [i * 2, i * 2 + 1])
            .map(|x| x + 1)
            .collect();
        values.par_iter_mut().for_each(|v| *v *= 2);
        values
            .par_chunks_mut(2)
            .enumerate()
            .for_each(|(chunk_idx, chunk)| {
                for v in chunk {
                    *v += chunk_idx as i32;
                }
            });
        assert_eq!(values, vec![2, 4, 7, 9, 12, 14, 17, 19]);
    }
}
