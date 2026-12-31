//! Суммы Mock в копейках. Знак движения задаёт сторона проводки.
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rub(i64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AmountError {
    UnsupportedCurrency,
    Negative,
    Rate,
    Shares,
    Overflow,
}

impl Rub {
    pub fn from_minor(amount: i64, currency: &str) -> Result<Self, AmountError> {
        if currency != "RUB" {
            return Err(AmountError::UnsupportedCurrency);
        }
        if amount < 0 {
            return Err(AmountError::Negative);
        }
        Ok(Self(amount))
    }

    pub fn minor(self) -> i64 {
        self.0
    }

    pub fn checked_add(self, other: Self) -> Result<Self, AmountError> {
        self.0
            .checked_add(other.0)
            .map(Self)
            .ok_or(AmountError::Overflow)
    }

    pub fn checked_sub(self, other: Self) -> Result<Self, AmountError> {
        Self::from_minor(
            self.0.checked_sub(other.0).ok_or(AmountError::Overflow)?,
            "RUB",
        )
    }

    /// Промежуточный результат i64 × 10 000 + 5 000 заведомо помещается в i128.
    pub fn fee(self, bps: u16) -> Result<Self, AmountError> {
        if bps > 10_000 {
            return Err(AmountError::Rate);
        }
        let rounded = (i128::from(self.0) * i128::from(bps) + 5_000) / 10_000;
        i64::try_from(rounded)
            .map(Self)
            .map_err(|_| AmountError::Overflow)
    }

    /// Наибольший остаток первым. При равенстве дополнительную копейку получает меньший ID.
    pub fn allocate(
        self,
        weights: &BTreeMap<Uuid, u32>,
    ) -> Result<BTreeMap<Uuid, Self>, AmountError> {
        if weights.is_empty() || weights.values().any(|&v| v == 0) {
            return Err(AmountError::Shares);
        }
        let total = weights
            .values()
            .try_fold(0_i128, |n, &v| n.checked_add(i128::from(v)))
            .ok_or(AmountError::Overflow)?;
        let mut remaining = self;
        let mut result = BTreeMap::new();
        let mut fractions = Vec::new();
        for (&id, &weight) in weights {
            let product = i128::from(self.0) * i128::from(weight);
            let part = Self(i64::try_from(product / total).map_err(|_| AmountError::Overflow)?);
            result.insert(id, part);
            remaining = remaining.checked_sub(part)?;
            fractions.push((std::cmp::Reverse(product % total), id));
        }
        fractions.sort_unstable();
        let extra = usize::try_from(remaining.0).map_err(|_| AmountError::Overflow)?;
        for (_, id) in fractions.into_iter().take(extra) {
            let amount = result.get_mut(&id).ok_or(AmountError::Shares)?;
            *amount = amount.checked_add(Self(1))?;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn amounts_and_allocation() {
        assert_eq!(Rub::from_minor(-1, "RUB"), Err(AmountError::Negative));
        assert_eq!(
            Rub::from_minor(10, "USD"),
            Err(AmountError::UnsupportedCurrency)
        );
        assert_eq!(
            Rub(i64::MAX).checked_add(Rub(1)),
            Err(AmountError::Overflow)
        );
        assert_eq!(Rub(1).checked_sub(Rub(2)), Err(AmountError::Negative));
        assert_eq!(Rub(5).fee(1_000), Ok(Rub(1)));
        assert_eq!(Rub(4).fee(1_000), Ok(Rub(0)));
        assert_eq!(Rub(i64::MAX).fee(10_000), Ok(Rub(i64::MAX)));
        assert_eq!(Rub(10).fee(10_001), Err(AmountError::Rate));
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let ratios = BTreeMap::from([(b, 1), (a, 1)]);
        assert_eq!(
            Rub(101).allocate(&ratios).unwrap(),
            BTreeMap::from([(a, Rub(51)), (b, Rub(50))])
        );
        assert_eq!(
            Rub(2).allocate(&BTreeMap::from([(a, 1), (b, 2)])).unwrap()[&b],
            Rub(1)
        );
        assert!(Rub(1).allocate(&BTreeMap::from([(a, 0)])).is_err());
    }
}
