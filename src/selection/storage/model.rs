//! Direct model transport and one shared budget for the complete typed V4/V5 body.
use super::{error, frame, Result, SelectionStorageError, SelectionStorageErrorKind as Kind};
use crate::EntityType;
use serde::{ser, Deserialize, Serialize, Serializer};

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct ModelBorrow<'a>(pub &'a EntityType);
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct ModelOwned(pub EntityType);

impl ser::Error for SelectionStorageError {
    fn custom<T: std::fmt::Display>(message: T) -> Self {
        error(Kind::InvalidSelection, message.to_string())
    }
}
#[derive(Default)]
pub(super) struct ModelBudget {
    values: usize,
    depth: usize,
    max_depth: usize,
    largest_container: usize,
    largest_string: usize,
}
pub(super) fn measure<T: Serialize>(value: &T) -> Result<ModelBudget> {
    let mut b = ModelBudget::default();
    value.serialize(&mut b)?;
    Ok(b)
}
impl ModelBudget {
    fn value(&mut self) -> Result<()> {
        self.values += 1;
        if self.values > frame::VALUE_LIMIT {
            return Err(error(Kind::LimitExceeded, "too many model values"));
        }
        Ok(())
    }
    fn text(&mut self, text: &str) -> Result<()> {
        self.value()?;
        self.largest_string = self.largest_string.max(text.len());
        if text.len() > frame::STRING_LIMIT {
            return Err(error(Kind::LimitExceeded, "model string too long"));
        }
        Ok(())
    }
    fn container(&mut self, len: Option<usize>) -> Result<Compound<'_>> {
        let len =
            len.ok_or_else(|| error(Kind::InvalidSelection, "model container requires a length"))?;
        self.value()?;
        self.largest_container = self.largest_container.max(len);
        if len > frame::COUNT_LIMIT || self.depth >= frame::DEPTH_LIMIT {
            return Err(error(Kind::LimitExceeded, "model count or depth exceeded"));
        }
        self.depth += 1;
        self.max_depth = self.max_depth.max(self.depth);
        Ok(Compound {
            budget: self,
            levels: 1,
        })
    }
}
pub(super) struct Compound<'a> {
    budget: &'a mut ModelBudget,
    levels: usize,
}
impl Compound<'_> {
    fn finish(self) -> Result<()> {
        self.budget.depth -= self.levels;
        Ok(())
    }
}
impl<'a> Serializer for &'a mut ModelBudget {
    type Ok = ();
    type Error = SelectionStorageError;
    type SerializeSeq = Compound<'a>;
    type SerializeTuple = Compound<'a>;
    type SerializeTupleStruct = Compound<'a>;
    type SerializeTupleVariant = Compound<'a>;
    type SerializeMap = Compound<'a>;
    type SerializeStruct = Compound<'a>;
    type SerializeStructVariant = Compound<'a>;
    fn serialize_bool(self, _: bool) -> Result<()> {
        self.value()
    }
    fn serialize_i8(self, _: i8) -> Result<()> {
        self.value()
    }
    fn serialize_i16(self, _: i16) -> Result<()> {
        self.value()
    }
    fn serialize_i32(self, _: i32) -> Result<()> {
        self.value()
    }
    fn serialize_i64(self, _: i64) -> Result<()> {
        self.value()
    }
    fn serialize_u8(self, _: u8) -> Result<()> {
        self.value()
    }
    fn serialize_u16(self, _: u16) -> Result<()> {
        self.value()
    }
    fn serialize_u32(self, _: u32) -> Result<()> {
        self.value()
    }
    fn serialize_u64(self, _: u64) -> Result<()> {
        self.value()
    }
    fn serialize_f64(self, _: f64) -> Result<()> {
        self.value()
    }
    fn serialize_f32(self, _: f32) -> Result<()> {
        Err(error(Kind::InvalidSelection, "f32 is outside V4 grammar"))
    }
    fn serialize_char(self, v: char) -> Result<()> {
        self.text(v.encode_utf8(&mut [0; 4]))
    }
    fn serialize_str(self, v: &str) -> Result<()> {
        self.text(v)
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<()> {
        Err(error(
            Kind::InvalidSelection,
            "binary is outside V4 grammar",
        ))
    }
    fn serialize_none(self) -> Result<()> {
        self.value()
    }
    fn serialize_some<T: ?Sized + Serialize>(self, v: &T) -> Result<()> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<()> {
        self.value()
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<()> {
        self.value()
    }
    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<()> {
        self.text(variant)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _: &'static str, v: &T) -> Result<()> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        v: &T,
    ) -> Result<()> {
        let c = self.container(Some(1))?;
        c.budget.text(variant)?;
        v.serialize(&mut *c.budget)?;
        c.finish()
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<Compound<'a>> {
        self.container(len)
    }
    fn serialize_tuple(self, len: usize) -> Result<Compound<'a>> {
        self.container(Some(len))
    }
    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<Compound<'a>> {
        self.container(Some(len))
    }
    fn serialize_map(self, len: Option<usize>) -> Result<Compound<'a>> {
        self.container(len)
    }
    fn serialize_struct(self, _: &'static str, len: usize) -> Result<Compound<'a>> {
        self.container(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Compound<'a>> {
        self.variant(variant, len)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Compound<'a>> {
        self.variant(variant, len)
    }
}
impl ModelBudget {
    fn variant(&mut self, variant: &str, len: usize) -> Result<Compound<'_>> {
        let outer = self.container(Some(1))?;
        outer.budget.text(variant)?;
        let mut inner = outer.budget.container(Some(len))?;
        inner.levels = 2;
        Ok(inner)
    }
}
impl ser::SerializeSeq for Compound<'_> {
    type Ok = ();
    type Error = SelectionStorageError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<()> {
        v.serialize(&mut *self.budget)
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}
impl ser::SerializeTuple for Compound<'_> {
    type Ok = ();
    type Error = SelectionStorageError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<()> {
        v.serialize(&mut *self.budget)
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}
impl ser::SerializeTupleStruct for Compound<'_> {
    type Ok = ();
    type Error = SelectionStorageError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<()> {
        v.serialize(&mut *self.budget)
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}
impl ser::SerializeTupleVariant for Compound<'_> {
    type Ok = ();
    type Error = SelectionStorageError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<()> {
        v.serialize(&mut *self.budget)
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}
impl ser::SerializeMap for Compound<'_> {
    type Ok = ();
    type Error = SelectionStorageError;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<()> {
        v.serialize(&mut *self.budget)
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<()> {
        v.serialize(&mut *self.budget)
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}
impl ser::SerializeStruct for Compound<'_> {
    type Ok = ();
    type Error = SelectionStorageError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, v: &T) -> Result<()> {
        self.budget.text(key)?;
        v.serialize(&mut *self.budget)
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}
impl ser::SerializeStructVariant for Compound<'_> {
    type Ok = ();
    type Error = SelectionStorageError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, v: &T) -> Result<()> {
        self.budget.text(key)?;
        v.serialize(&mut *self.budget)
    }
    fn end(self) -> Result<()> {
        self.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measurement_uses_one_global_budget_and_exact_boundaries() {
        assert!(measure(&vec![0u8; frame::COUNT_LIMIT]).is_ok());
        assert_eq!(
            measure(&vec![0u8; frame::COUNT_LIMIT + 1])
                .err()
                .unwrap()
                .kind,
            Kind::LimitExceeded
        );
        assert!(measure(&"x".repeat(frame::STRING_LIMIT)).is_ok());
        assert_eq!(
            measure(&"x".repeat(frame::STRING_LIMIT + 1))
                .err()
                .unwrap()
                .kind,
            Kind::LimitExceeded
        );
        assert_eq!(
            measure(&vec![vec![0u8; frame::COUNT_LIMIT]; 4])
                .err()
                .unwrap()
                .kind,
            Kind::LimitExceeded
        );
        let mut v = serde_json::Value::Null;
        for _ in 0..frame::DEPTH_LIMIT {
            v = serde_json::json!([v]);
        }
        assert!(measure(&v).is_ok());
        v = serde_json::json!([v]);
        assert_eq!(measure(&v).err().unwrap().kind, Kind::LimitExceeded);
    }
}
