//! Generational entity identifiers and allocator.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A generational handle referencing a simulation entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntityId {
    pub index: u32,
    pub generation: u32,
}

impl EntityId {
    pub const fn new(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    pub const fn to_u64(self) -> u64 {
        ((self.generation as u64) << 32) | (self.index as u64)
    }

    pub const fn from_u64(raw: u64) -> Self {
        Self {
            index: raw as u32,
            generation: (raw >> 32) as u32,
        }
    }
}

impl fmt::Display for EntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "e{}v{}", self.index, self.generation)
    }
}

#[derive(Debug, Clone)]
struct Slot {
    generation: u32,
    alive: bool,
}

/// Allocates and recycles generational [`EntityId`] handles.
#[derive(Debug, Default, Clone)]
pub struct EntityAllocator {
    slots: Vec<Slot>,
    free_list: Vec<u32>,
    alive_count: usize,
}

impl EntityAllocator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Spawn a new entity handle, recycling a freed slot if available.
    pub fn spawn(&mut self) -> EntityId {
        self.alive_count += 1;
        if let Some(index) = self.free_list.pop() {
            let slot = &mut self.slots[index as usize];
            slot.alive = true;
            EntityId::new(index, slot.generation)
        } else {
            let index = self.slots.len() as u32;
            self.slots.push(Slot {
                generation: 1,
                alive: true,
            });
            EntityId::new(index, 1)
        }
    }

    /// Despawn an entity handle. Returns `true` if the entity was alive.
    pub fn despawn(&mut self, id: EntityId) -> bool {
        let Some(slot) = self.slots.get_mut(id.index as usize) else {
            return false;
        };
        if !slot.alive || slot.generation != id.generation {
            return false;
        }
        slot.alive = false;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        self.free_list.push(id.index);
        self.alive_count -= 1;
        true
    }

    /// Check whether an entity handle is currently alive.
    pub fn is_alive(&self, id: EntityId) -> bool {
        self.slots
            .get(id.index as usize)
            .is_some_and(|slot| slot.alive && slot.generation == id.generation)
    }

    pub fn len(&self) -> usize {
        self.alive_count
    }

    pub fn is_empty(&self) -> bool {
        self.alive_count == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.slots.iter().enumerate().filter_map(|(idx, slot)| {
            slot.alive
                .then_some(EntityId::new(idx as u32, slot.generation))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generational_recycling_invalidates_old_handles() {
        let mut alloc = EntityAllocator::new();
        let a = alloc.spawn();
        let b = alloc.spawn();
        assert_eq!(alloc.len(), 2);
        assert!(alloc.is_alive(a));
        assert!(alloc.is_alive(b));

        assert!(alloc.despawn(a));
        assert!(!alloc.is_alive(a));
        assert!(!alloc.despawn(a));
        assert_eq!(alloc.len(), 1);

        let c = alloc.spawn();
        assert_eq!(c.index, a.index);
        assert_ne!(c.generation, a.generation);
        assert!(alloc.is_alive(c));
        assert!(!alloc.is_alive(a));
        assert_eq!(EntityId::from_u64(c.to_u64()), c);
    }
}
