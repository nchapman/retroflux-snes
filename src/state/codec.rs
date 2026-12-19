//! Fixed-width fields, decoded into a fresh, already allocated candidate.
//! Never take a collection length, allocation size or pointer from the wire.

use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

pub(crate) trait Field {
    const SIZE: usize;
    fn save(&self, out: &mut Writer<'_>) -> Result<()>;
    fn load(&mut self, input: &mut Reader<'_>) -> Result<()>;
}

macro_rules! record {
    ($($layout:tt)*) => {
        retroflux_state::state_record!($crate::state::Field, retroflux_state::Error,
            const SIZE, save, load; $($layout)*);
    };
}
pub(crate) use record;

macro_rules! tags {
    ($($layout:tt)*) => {
        retroflux_state::state_tags!($crate::state::Field, retroflux_state::Error,
            const SIZE, save, load; $($layout)*);
    };
}
pub(crate) use tags;

macro_rules! scalars {
    ($($ty:ty),+) => { $(
        impl Field for $ty {
            const SIZE: usize = <Self as State>::SIZE;

            fn save(&self, out: &mut Writer<'_>) -> Result<()> {
                out.write(self)
            }

            fn load(&mut self, input: &mut Reader<'_>) -> Result<()> {
                *self = input.read()?;
                Ok(())
            }
        }
    )+ };
}
scalars!(bool, u8, i8, u16, i16, u32, i32, u64, i64);

// Only small DSP ring indices are stored as usize in the machine.
impl Field for usize {
    const SIZE: usize = 1;

    fn save(&self, out: &mut Writer<'_>) -> Result<()> {
        let index = u8::try_from(*self).map_err(|_| Error::new(out.position(), Kind::Overflow))?;
        out.write(&index)
    }

    fn load(&mut self, input: &mut Reader<'_>) -> Result<()> {
        *self = usize::from(input.read::<u8>()?);
        Ok(())
    }
}

record!((i16, i16) { 0, 1 } skip { .. });

impl<T: Field, const N: usize> Field for [T; N] {
    const SIZE: usize = N * T::SIZE;

    fn save(&self, out: &mut Writer<'_>) -> Result<()> {
        for item in self {
            item.save(out)?;
        }
        Ok(())
    }

    fn load(&mut self, input: &mut Reader<'_>) -> Result<()> {
        for item in self {
            item.load(input)?;
        }
        Ok(())
    }
}

impl<const N: usize> Field for Box<[u8; N]> {
    const SIZE: usize = N;

    fn save(&self, out: &mut Writer<'_>) -> Result<()> {
        out.bytes(self.as_slice())
    }

    fn load(&mut self, input: &mut Reader<'_>) -> Result<()> {
        input.bytes_into(self.as_mut_slice())
    }
}

impl<const N: usize> Field for Box<[u16; N]> {
    const SIZE: usize = N * 2;

    fn save(&self, out: &mut Writer<'_>) -> Result<()> {
        for word in self.iter() {
            out.bytes(&word.to_le_bytes())?;
        }
        Ok(())
    }

    fn load(&mut self, input: &mut Reader<'_>) -> Result<()> {
        let words = input.bytes(Self::SIZE)?.as_chunks::<2>().0;
        for (word, &bytes) in self.iter_mut().zip(words) {
            *word = u16::from_le_bytes(bytes);
        }
        Ok(())
    }
}
