//! Fixed-width fields, decoded into a fresh, already allocated candidate.
//! Never take a collection length, allocation size or pointer from the wire.

use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

pub(crate) trait Field {
    const SIZE: usize;
    fn save(&self, out: &mut Writer<'_>) -> Result<()>;
    fn load(&mut self, input: &mut Reader<'_>) -> Result<()>;
}

pub(crate) const fn field_size<S, T: Field>(_: fn(&S) -> &T) -> usize {
    T::SIZE
}

/// A single explicit field order for size, encoding and decoding. Exhaustive
/// destructuring forces new machine fields to be saved or explicitly skipped.
macro_rules! record {
    ($name:ty { $($field:ident),+ $(,)? } $(skip { $($(#[$attr:meta])* $skip:ident),* $(,)? })?) => {
        impl $crate::state::Field for $name {
            const SIZE: usize = 0 $(+ $crate::state::field_size::<Self, _>(|s| &s.$field))+;

            fn save(&self, out: &mut retroflux_state::Writer<'_>) -> retroflux_state::Result<()> {
                let Self { $($field,)+ $($($(#[$attr])* $skip: _,)*)? } = self;
                $($field.save(out)?;)+
                Ok(())
            }

            fn load(&mut self, input: &mut retroflux_state::Reader<'_>) -> retroflux_state::Result<()> {
                $(self.$field.load(input)?;)+
                Ok(())
            }
        }
    };
}
pub(crate) use record;

macro_rules! tags {
    ($name:ty { $($variant:ident = $tag:literal),+ $(,)? }) => {
        impl $crate::state::Field for $name {
            const SIZE: usize = 1;

            fn save(&self, out: &mut retroflux_state::Writer<'_>) -> retroflux_state::Result<()> {
                let tag: u8 = match self { $(Self::$variant => $tag,)+ };
                out.write(&tag)
            }

            fn load(&mut self, input: &mut retroflux_state::Reader<'_>) -> retroflux_state::Result<()> {
                *self = match input.read::<u8>()? {
                    $($tag => Self::$variant,)+
                    value => return Err(retroflux_state::Error::new(input.position() - 1,
                        retroflux_state::Kind::Invalid { field: stringify!($name), value })),
                };
                Ok(())
            }
        }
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

impl Field for (i16, i16) {
    const SIZE: usize = 4;

    fn save(&self, out: &mut Writer<'_>) -> Result<()> {
        out.write(&self.0)?;
        out.write(&self.1)
    }

    fn load(&mut self, input: &mut Reader<'_>) -> Result<()> {
        *self = (input.read()?, input.read()?);
        Ok(())
    }
}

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
        self.copy_from_slice(input.bytes(N)?);
        Ok(())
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
