use std::mem;
use std::rc::Rc;

use super::reference::{from_key, key};
use crate::error::MemoryPackError;
use crate::graph::arena::{GraphArena, WriterGraphContext};
use crate::graph::{MemoryPackCircular, MemoryPackReference};
use crate::reader::MemoryPackReader;
use crate::serialization::state::{reader_graph, writer_graph};
use crate::state::{MemoryPackReaderOptionalState, MemoryPackWriterOptionalState};
use crate::traits::{MemoryPackDeserialize, MemoryPackSerialize};
use crate::writer::MemoryPackWriter;

pub struct MemoryPackGraph<T> {
    pub root: MemoryPackReference<T>,
    arena: Rc<GraphArena>
}

impl<T: 'static> MemoryPackGraph<T> {
    pub fn new(value: T) -> Self {
        let mut arena = GraphArena::new();
        let root = from_key(arena.insert(value));

        Self {
            root,
            arena: Rc::new(arena)
        }
    }

    pub fn insert<N: 'static>(
        &mut self,
        value: N
    ) -> Result<MemoryPackReference<N>, MemoryPackError> {
        let arena = Rc::get_mut(&mut self.arena)
            .ok_or(MemoryPackError::ObjectReferenceUpdateNotFound(key(self.root).error_id()))?;

        Ok(from_key(arena.insert(value)))
    }

    pub fn get<N: 'static>(
        &self,
        reference: MemoryPackReference<N>
    ) -> Result<&N, MemoryPackError> {
        self.arena.get(key(reference))
    }

    pub fn get_mut<N: 'static>(
        &mut self,
        reference: MemoryPackReference<N>
    ) -> Result<&mut N, MemoryPackError> {
        let arena = Rc::get_mut(&mut self.arena)
            .ok_or(MemoryPackError::ObjectReferenceUpdateNotFound(key(reference).error_id()))?;

        arena.get_mut(key(reference))
    }
}

impl<T: MemoryPackCircular + 'static> MemoryPackSerialize for MemoryPackGraph<T> {
    fn serialize(&self, writer: &mut MemoryPackWriter) -> Result<(), MemoryPackError> {
        let state = writer.optional_state.get_or_insert_with(MemoryPackWriterOptionalState::new);
        let previous =
            writer_graph(state).replace(Box::new(WriterGraphContext::new(Rc::clone(&self.arena))));
        let result = self.root.serialize(writer);
        let state = writer.optional_state.get_or_insert_with(MemoryPackWriterOptionalState::new);
        *writer_graph(state) = previous;

        result
    }
}

impl<'de, T: MemoryPackCircular + 'static> MemoryPackDeserialize<'de> for MemoryPackGraph<T> {
    fn deserialize(reader: &mut MemoryPackReader<'de>) -> Result<Self, MemoryPackError> {
        let state = reader.optional_state.get_or_insert_with(MemoryPackReaderOptionalState::new);
        let previous = reader_graph(state).replace(Box::new(GraphArena::new()));
        let result = MemoryPackReference::<T>::deserialize(reader);
        let state = reader.optional_state.get_or_insert_with(MemoryPackReaderOptionalState::new);
        let arena = mem::replace(reader_graph(state), previous);
        let root = result?;
        let arena = arena.ok_or(MemoryPackError::ObjectReferenceNotFound(key(root).error_id()))?;

        Ok(Self {
            root,
            arena: Rc::from(arena)
        })
    }
}
