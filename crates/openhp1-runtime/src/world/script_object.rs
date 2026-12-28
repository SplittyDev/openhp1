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
//! them as actors), and their identities are runtime objects that belong to
//! the game session, which saves leave out.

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

/// The script state that outlives a level: the objects constructed with
/// `new`, which live in the transient package rather than the level, the
/// script console among them, and the viewport the console belongs to.
///
/// `UGameEngine::LoadMap` replaces only the level, so these keep their
/// values across travel. The old level's actors do not survive here: the
/// original's garbage collector nulls only references to pending-kill objects
/// (HP2 Core.dll 0x1016ca60) and keeps any other still-referenced object
/// alive, but the runtime drops the old level whole, so a carried reference
/// to one of its objects reads as `None`.
#[derive(Debug, Default)]
pub struct PersistentObjects {
    script_console: Option<ScriptConsole>,
    console_slot: Option<usize>,
    objects: Vec<PersistentObject>,
    next_script_object: usize,
    class_unique: HashMap<ObjectId, u32>,
    host_player_instance: InstanceState,
    handle_objects: Vec<ObjectId>,
    persistent_actors: BTreeMap<String, Vec<u8>>,
}

#[derive(Debug)]
struct PersistentObject {
    slot: usize,
    class: ObjectId,
    name: Option<String>,
    instance: InstanceState,
    state: Option<Option<String>>,
}

impl PersistentObjects {
    /// The state a new game starts with: no objects yet, and the frontend's
    /// console.
    pub fn new(script_console: Option<ScriptConsole>) -> Self {
        Self {
            script_console,
            next_script_object: SCRIPT_OBJECT_SLOT_BASE,
            ..Self::default()
        }
    }

    /// Replaces the persistent actors remembered for each map with a save's;
    /// see [`ScriptRuntime::persistent_actors`]. HP2's `Core.dll`
    /// `LoadPersistentActorCache` (`0x10157e20`) likewise empties its cache
    /// before it copies the save slot's records in.
    pub fn set_persistent_actors(&mut self, actors: BTreeMap<String, Vec<u8>>) {
        self.persistent_actors = actors;
    }
}

impl ScriptRuntime {
    /// Takes the state that outlives this runtime's level; see
    /// [`PersistentObjects`].
    pub fn take_persistent_objects(&mut self) -> PersistentObjects {
        let carried = self.script_objects.keys().copied().collect::<HashSet<_>>();
        let level = self.level_package.clone();
        let mut objects = Vec::with_capacity(carried.len());
        for &slot in &carried {
            let Some(class) = self.script_objects.remove(&slot) else {
                continue;
            };
            let object = runtime_actor_id(slot);
            self.object_actors.remove(&object);
            self.actor_objects.remove(&slot);
            let mut instance = self.instances.remove(&slot).unwrap_or_default();
            drop_level_references(&mut instance, &carried, level.as_deref());
            self.state_frames.remove(&slot);
            objects.push(PersistentObject {
                slot,
                class,
                name: self.script_object_names.remove(&slot),
                instance,
                state: self.actor_states.remove(&slot),
            });
        }
        objects.sort_by_key(|object| object.slot);
        let mut host_player_instance = std::mem::take(&mut self.host_player_instance);
        drop_level_references(&mut host_player_instance, &carried, level.as_deref());
        PersistentObjects {
            script_console: self.script_console,
            console_slot: self.console_slot.take(),
            objects,
            next_script_object: self.next_script_object,
            class_unique: std::mem::take(&mut self.class_unique),
            host_player_instance,
            handle_objects: std::mem::take(&mut self.handle_objects),
            persistent_actors: std::mem::take(&mut self.persistent_actors),
        }
    }

    /// Installs state another runtime's level left behind, before this
    /// runtime constructs objects or hands out object handles. Handles keep
    /// their numbers, so values that hold them stay valid.
    pub fn restore_persistent_objects(&mut self, objects: PersistentObjects) -> DispatchResult<()> {
        if !self.handle_objects.is_empty() || !self.script_objects.is_empty() {
            return Err(DispatchError::UnresolvedObject {
                message: "persistent objects arrive after the runtime started".to_owned(),
            });
        }
        self.script_console = objects.script_console;
        self.console_slot = objects.console_slot;
        self.next_script_object = objects.next_script_object;
        self.class_unique = objects.class_unique;
        self.host_player_instance = objects.host_player_instance;
        self.persistent_actors = objects.persistent_actors;
        for (index, object) in objects.handle_objects.iter().enumerate() {
            let handle = i32::try_from(index + 1).map_err(|_| DispatchError::ObjectLimit)?;
            self.object_handles.insert(object.clone(), handle);
        }
        self.handle_objects = objects.handle_objects;
        for object in objects.objects {
            let id = runtime_actor_id(object.slot);
            self.object_actors.insert(id.clone(), object.slot);
            self.actor_objects.insert(object.slot, id);
            self.script_objects.insert(object.slot, object.class);
            if let Some(name) = object.name {
                self.script_object_names.insert(object.slot, name);
            }
            self.instances.insert(object.slot, object.instance);
            if let Some(state) = object.state {
                self.actor_states.insert(object.slot, state);
            }
        }
        Ok(())
    }
}

/// Clears references to objects of the level being left: its actors and
/// any runtime actor, which are not carried.
fn drop_level_references(
    instance: &mut InstanceState,
    carried: &HashSet<usize>,
    level: Option<&str>,
) {
    fn visit(value: &mut StoredValue, carried: &HashSet<usize>, level: Option<&str>) {
        match value {
            StoredValue::Array(values) => {
                for value in values {
                    visit(value, carried, level);
                }
            }
            StoredValue::Object(object) => {
                let stale = object.as_ref().is_some_and(|object| {
                    if object.package.as_ref() == "<runtime>" {
                        !carried.contains(&object.export_index)
                    } else {
                        Some(object.package.as_ref()) == level
                    }
                });
                if stale {
                    *object = None;
                }
            }
            _ => {}
        }
    }
    for value in instance.values_mut() {
        visit(value, carried, level);
    }
}
