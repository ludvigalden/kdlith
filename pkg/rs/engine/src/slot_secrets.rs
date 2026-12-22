//! What of a context slot's value is secret, for where a reading hands
//! slot values out: a slot a secret field sets holds that field's value,
//! and any slot may hold an object with a secret field.

use std::collections::BTreeSet;

use kdlith_model::Value;

use crate::bind::tables;
use crate::definition::Definition;
use crate::names::Sym;
use crate::types::{OutputPolicy, Sensitivity};
use crate::withhold;

/// The slots of a definition whose values an output policy withholds.
#[derive(Clone, Debug)]
pub struct SlotSecrets<'d> {
    def: &'d Definition,
    policy: Option<OutputPolicy>,
    /// The slots some secret field sets.
    set: BTreeSet<Sym>,
}

impl<'d> SlotSecrets<'d> {
    /// The secrets of `def`'s slots under `policy`, or under each
    /// sensitivity's default where none is named.
    pub fn new(def: &'d Definition, policy: Option<OutputPolicy>) -> Self {
        let mut secrets = Self {
            def,
            policy,
            set: BTreeSet::new(),
        };
        if !withhold::any_holds(def, &|held| secrets.withholds(held)) {
            return secrets;
        }
        for slot in tables::build(def).slots {
            let mut said = slot.sensitivities.iter();
            if said.any(|held| secrets.withholds(*held)) {
                secrets.set.insert(slot.name);
            }
        }
        secrets
    }

    fn policy_for(&self, held: Sensitivity) -> OutputPolicy {
        self.policy
            .unwrap_or_else(|| OutputPolicy::default_for(held))
    }

    fn withholds(&self, held: Sensitivity) -> bool {
        self.policy_for(held) != OutputPolicy::Emit
    }

    /// `value`, held by the slot `name`, as the policy leaves it: `None`
    /// where it is left out.
    pub fn shown(&self, name: &str, value: &Value) -> Option<Value> {
        let name = self.def.names.get(name);
        let slot = self.def.slots.iter().find(|slot| Some(slot.name) == name);
        let Some(slot) = slot else {
            return Some(value.clone());
        };
        if self.set.contains(&slot.name) {
            let policy = self.policy.unwrap_or(OutputPolicy::Redact);
            return policy.apply(value.clone());
        }
        let policy = |held| self.policy_for(held);
        Some(withhold::withhold(
            self.def,
            &slot.ty,
            value.clone(),
            &policy,
        ))
    }

    /// Whether some of `value`, held by the slot `name`, is withheld.
    pub fn keeps(&self, name: &str, value: &Value) -> bool {
        self.shown(name, value).as_ref() != Some(value)
    }
}
