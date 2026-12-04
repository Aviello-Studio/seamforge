pub mod prelude {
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
        pub fn map_init<T, Init, B, F>(
            self,
            init: Init,
            mut f: F,
        ) -> SeqParIter<std::vec::IntoIter<B>>
        where
            Init: Fn() -> T,
            F: FnMut(&mut T, I::Item) -> B,
        {
            let mut state = init();
            let out: Vec<B> = self.0.map(|item| f(&mut state, item)).collect();
            SeqParIter(out.into_iter())
        }

        #[inline]
        pub fn for_each<F>(self, f: F)
        where
            F: FnMut(I::Item),
        {
            self.0.for_each(f);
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

    impl<'data, T: 'data> IntoParallelRefIterator<'data> for Vec<T> {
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

    impl<'data, T: 'data> IntoParallelRefMutIterator<'data> for Vec<T> {
        type Item = &'data mut T;
        type Iter = std::slice::IterMut<'data, T>;

        #[inline]
        fn par_iter_mut(&'data mut self) -> SeqParIter<Self::Iter> {
            SeqParIter(self.iter_mut())
        }
    }

    pub trait ParallelSliceMut<T> {
        fn par_chunks_mut(&mut self, chunk_size: usize) -> SeqParIter<std::slice::ChunksMut<'_, T>>;
    }

    impl<T> ParallelSliceMut<T> for [T] {
        #[inline]
        fn par_chunks_mut(&mut self, chunk_size: usize) -> SeqParIter<std::slice::ChunksMut<'_, T>> {
            SeqParIter(self.chunks_mut(chunk_size))
        }
    }

    impl<T> ParallelSliceMut<T> for Vec<T> {
        #[inline]
        fn par_chunks_mut(&mut self, chunk_size: usize) -> SeqParIter<std::slice::ChunksMut<'_, T>> {
            SeqParIter(self.chunks_mut(chunk_size))
        }
    }
}
