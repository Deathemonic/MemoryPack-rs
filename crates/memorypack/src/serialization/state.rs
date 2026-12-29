use std::any::Any;
use std::collections::HashMap;
use std::ptr;

use crate::error::MemoryPackError;
use crate::graph::arena::{GraphArena, ReferenceKey, WriterGraphContext};

#[derive(Default)]
pub struct MemoryPackWriterOptionalState {
    inner: Box<WriterOptionalStateInner>
}

#[derive(Default)]
pub struct MemoryPackReaderOptionalState {
    inner: Box<ReaderOptionalStateInner>
}

#[derive(Default)]
struct WriterOptionalStateInner {
    next_id: u32,
    object_references: HashMap<usize, u32>,
    graph: Option<Box<WriterGraphContext>>
}

#[derive(Default)]
struct ReaderOptionalStateInner {
    referenced_objects: HashMap<u32, Box<dyn Any>>,
    graph: Option<Box<GraphArena>>
}

impl MemoryPackWriterOptionalState {
    pub fn new() -> Self { Self::default() }

    pub fn reset(&mut self) {
        self.inner.object_references.clear();
        self.inner.graph = None;
        self.inner.next_id = 0;
    }

    pub fn get_or_add_reference<T: ?Sized>(&mut self, value: &T) -> (bool, u32) {
        let ptr = ptr::from_ref::<T>(value).cast::<()>().addr();

        if let Some(&id) = self.inner.object_references.get(&ptr) {
            (true, id)
        } else {
            let id = self.inner.next_id;

            self.inner.next_id += 1;
            self.inner.object_references.insert(ptr, id);

            (false, id)
        }
    }
}

impl MemoryPackReaderOptionalState {
    pub fn new() -> Self { Self::default() }

    pub fn reset(&mut self) {
        self.inner.referenced_objects.clear();
        self.inner.graph = None;
    }

    pub fn get_object_reference<T: 'static + Clone>(&self, id: u32) -> Result<T, MemoryPackError> {
        self.inner
            .referenced_objects
            .get(&id)
            .and_then(|boxed: &Box<dyn Any>| boxed.downcast_ref::<T>())
            .cloned()
            .ok_or(MemoryPackError::ObjectReferenceNotFound(id))
    }

    pub fn add_object_reference<T: 'static>(
        &mut self,
        id: u32,
        value: T
    ) -> Result<(), MemoryPackError> {
        if self.inner.referenced_objects.contains_key(&id) {
            return Err(MemoryPackError::ObjectReferenceAlreadyAdded(id));
        }

        self.inner.referenced_objects.insert(id, Box::new(value));

        Ok(())
    }

    pub fn update_object_reference<T: 'static>(
        &mut self,
        id: u32,
        value: T
    ) -> Result<(), MemoryPackError> {
        self.inner.referenced_objects.get_mut(&id).map_or(
            Err(MemoryPackError::ObjectReferenceUpdateNotFound(id)),
            |entry| {
                *entry = Box::new(value);
                Ok(())
            }
        )
    }
}

pub fn writer_graph(
    state: &mut MemoryPackWriterOptionalState
) -> &mut Option<Box<WriterGraphContext>> {
    &mut state.inner.graph
}

pub fn reader_graph(state: &mut MemoryPackReaderOptionalState) -> &mut Option<Box<GraphArena>> {
    &mut state.inner.graph
}

pub fn graph_reference(
    state: &mut MemoryPackWriterOptionalState,
    key: ReferenceKey
) -> Result<(bool, u32), MemoryPackError> {
    let context = state
        .inner
        .graph
        .as_mut()
        .ok_or(MemoryPackError::ObjectReferenceNotFound(key.error_id()))?;

    if let Some(&reference_id) = context.references.get(&key) {
        return Ok((true, reference_id));
    }

    let reference_id = state.inner.next_id;
    state.inner.next_id += 1;
    context.references.insert(key, reference_id);

    Ok((false, reference_id))
}
