//! Non-Actor objects that UnrealScript constructs with `new`.
//!
//! `UObject::execNew` (HP2 Core.dll 0x10142e20) evaluates its outer, name,
//! flags, and class operands, substitutes the transient package for a null
//! outer, and calls `StaticConstructObject(Class, Outer, Name, Flags &
//! 0x704005)`. That copies the class defaults into a new object and runs no
//! script: UWindow, for example, calls `Created` on each window itself.
//!
//! Each constructed object gets an execution slot that the interpreter treats
//! like an actor's index, so its `Self`, instance, state, and re-entrant calls
//! use the same paths as actors. Slots start at [`SCRIPT_OBJECT_SLOT_BASE`],
//! are never registered as actors (so nothing ticks, collides, or iterates
//! them as actors), and their identities are runtime objects, which saves
//! leave out like spawned actors.

use super::*;

/// The first execution slot of a constructed object, above every actor
/// index.
pub(super) const SCRIPT_OBJECT_SLOT_BASE: usize = 0x8000_0000;

impl ScriptRuntime {
    /// The class of the actor or constructed object that runs in `slot`.
    pub(super) fn execution_class_id(&self, slot: usize) -> Option<ObjectId> {
        self.actor_classes
            .get(&slot)
            .or_else(|| self.script_objects.get(&slot))
            .cloned()
    }

    /// Reports whether `slot`, such as an action's actor, belongs to an
    /// object constructed with `new` rather than to an actor. Such a slot
    /// names no scene actor.
    pub fn is_script_object(&self, slot: usize) -> bool {
        self.script_objects.contains_key(&slot)
    }

    /// The name of the runtime object in `slot`: its class name and a number,
    /// as `MakeUniqueObjectName` names an object constructed without one.
    pub(super) fn runtime_object_name(&mut self, slot: usize) -> DispatchResult<String> {
        if let Some(name) = self.script_object_names.get(&slot) {
            return Ok(name.clone());
        }
        let class = self
            .execution_class_id(slot)
            .ok_or(DispatchError::UnregisteredActor { actor: slot })?;
        let class = self.resolved_object(&class)?;
        let summary = class.package.summary();
        let class_name = summary.name(summary.exports[class.export_index].object_name);
        Ok(format!("{class_name}{slot}"))
    }

    /// Constructs an object of the class `class` refers to and returns its
    /// handle.
    pub(super) fn construct_object(&mut self, class: &Value) -> DispatchResult<Value> {
        let class = match class {
            Value::Object(handle) if *handle > 0 => self.object_for_handle(*handle)?,
            value => {
                return Err(DispatchError::UnresolvedObject {
                    message: format!("new requires a class, found {}", value.kind()),
                });
            }
        };
        let class = self.resolved_object(&class)?;
        self.construct_class_object(&class).map(Value::Object)
    }

    /// Constructs an object of `class` from its defaults and returns its
    /// handle.
    pub(super) fn construct_class_object(&mut self, class: &ResolvedObject) -> DispatchResult<i32> {
        let instance = self.load_class_defaults(class, 0)?;
        let class_id = object_id(&class.package, class.export_index);
        let unique = self.class_unique.entry(class_id.clone()).or_default();
        let summary = class.package.summary();
        let name = format!(
            "{}{}",
            summary.name(summary.exports[class.export_index].object_name),
            *unique
        );
        *unique += 1;
        let slot = self.next_script_object;
        self.next_script_object =
            slot.checked_add(1)
                .ok_or_else(|| DispatchError::UnresolvedObject {
                    message: "too many constructed objects".to_owned(),
                })?;
        let object = runtime_actor_id(slot);
        self.object_actors.insert(object.clone(), slot);
        self.actor_objects.insert(slot, object.clone());
        self.script_objects.insert(slot, class_id);
        self.script_object_names.insert(slot, name);
        self.instances.insert(slot, instance);
        self.object_handle(object)
    }

    /// `LevelInfo.GetLocalURL`: `ALevelInfo::execGetLocalURL` (HP2 Engine.dll
    /// 0x10415250) returns the level's `URL.String()`. The runtime keeps only
    /// the URL's map, the loaded level's file name; travel options are not
    /// kept.
    pub(super) fn local_url(&self) -> String {
        self.level_package
            .as_deref()
            .and_then(|path| Path::new(path).file_name())
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned()
    }
}
