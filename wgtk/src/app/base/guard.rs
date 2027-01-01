//! What the entities and components held by an app are reached through, see [`EntityGuard`] and [`ComponentGuard`].

use std::ops::{Deref, DerefMut};
use std::cell::Cell;
use std::any::Any;
use std::rc::Rc;
use std::fmt;
use std::io;

use super::registration::other_type;


/// An entity of this base, held for as long as this is kept: the struct itself, see [`Ctx::entity`]. Nothing else reaches it
/// meanwhile, nor is any of its functions called. The context isn't borrowed.
///
/// If the entity is destroyed meanwhile, this one is the last to have it.
///
/// [`Ctx::entity`]: super::Ctx::entity
#[derive(Debug)]
pub struct EntityGuard<E: 'static>(ModelGuard<E>);

impl<E> EntityGuard<E> {
    /// The entity that was in there.
    pub(super) fn new(guard: ModelGuard<E>) -> Self {
        Self(guard)
    }
}

impl<E> Deref for EntityGuard<E> {
    type Target = E;
    fn deref(&self) -> &E {
        self.0.get()
    }
}

impl<E> DerefMut for EntityGuard<E> {
    fn deref_mut(&mut self) -> &mut E {
        self.0.get_mut()
    }
}

/// A component of an entity of this base, held for as long as this is kept: the struct itself, see [`Ctx::component`]. Its
/// entity can still be reached, as can its other components.
///
/// If the component is removed meanwhile, this one is the last to have it.
///
/// [`Ctx::component`]: super::Ctx::component
#[derive(Debug)]
pub struct ComponentGuard<C: 'static>(ModelGuard<C>);

impl<C> ComponentGuard<C> {
    /// The component that was in there.
    pub(super) fn new(guard: ModelGuard<C>) -> Self {
        Self(guard)
    }
}

impl<C> Deref for ComponentGuard<C> {
    type Target = C;
    fn deref(&self) -> &C {
        self.0.get()
    }
}

impl<C> DerefMut for ComponentGuard<C> {
    fn deref_mut(&mut self) -> &mut C {
        self.0.get_mut()
    }
}

/// Where the app keeps the struct of an entity or of a component, of any type: empty while it is made, or while something has
/// it. All its clones are the same slot.
#[derive(Clone, Default)]
pub struct ModelSlot(Rc<Cell<Option<Box<dyn Any>>>>);

impl fmt::Debug for ModelSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ModelSlot")
    }
}

impl ModelSlot {

    /// Take what is in there, to be put back with [`Self::put`]: none if something has it.
    pub fn take(&self) -> Option<Box<dyn Any>> {
        self.0.take()
    }

    /// Put this in there.
    pub fn put(&self, model: Box<dyn Any>) {
        self.0.set(Some(model));
    }

    /// Take what is in there, put back once the guard is dropped: an error if something has it, or if it is of another type.
    pub fn guard<Model: 'static>(&self) -> io::Result<ModelGuard<Model>> {

        let model = self.take()
            .ok_or_else(|| io::Error::new(io::ErrorKind::ResourceBusy, "something has it already"))?;

        match model.downcast::<Model>() {
            Ok(model) => Ok(ModelGuard { slot: self.clone(), model: Some(model) }),
            Err(model) => {
                self.put(model);
                Err(other_type())
            }
        }

    }

}

/// What was taken out of a [`ModelSlot`], put back there as this is dropped.
#[derive(Debug)]
pub struct ModelGuard<Model: 'static> {
    /// Where it goes back.
    slot: ModelSlot,
    /// The struct itself, there until this is dropped.
    model: Option<Box<Model>>,
}

impl<Model> ModelGuard<Model> {

    /// The struct.
    pub fn get(&self) -> &Model {
        self.model.as_ref().expect("only taken as it is dropped")
    }

    /// The struct, to be changed.
    pub fn get_mut(&mut self) -> &mut Model {
        self.model.as_mut().expect("only taken as it is dropped")
    }

}

impl<Model> Drop for ModelGuard<Model> {
    fn drop(&mut self) {
        if let Some(model) = self.model.take() {
            self.slot.put(model);
        }
    }
}
