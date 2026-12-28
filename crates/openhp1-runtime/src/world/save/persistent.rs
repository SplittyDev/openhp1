//! HP2's persistent actors: what a level remembers when the player returns.
//!
//! `harry.LoadLevel` issues the console command `SAVEPACTORS` before it
//! travels, and `UGameEngine::Exec` answers it with
//! `ULevel::SavePersistentActors` (HP2 `Engine.dll` `0x103b9030`). When
//! `UGameEngine::LoadMap` next opens the map it calls
//! `ULevel::LoadPersistentActors` (`0x103b9e40`) before it spawns the
//! `GameInfo` and sends the begin-play events. HP1 has neither.

use super::*;

const PERSISTENT_MAGIC: [u8; 4] = *b"OHPA";
const PERSISTENT_VERSION: u16 = 1;
/// `CPF_Native | CPF_Transient`, which
/// `UStruct::SerializeTaggedPersistentProperties` skips (HP2 `Core.dll`
/// `0x1012984a` and `0x10129853`).
const PROPERTY_UNSAVED: u32 = 0x0000_1000 | 0x0000_2000;

/// The size and modification time of a map file. Retail stores both with a
/// map's persistent actors and refuses them for a changed map.
type MapStamp = (u64, u64);

struct SavedPersistentActor {
    /// The actor's name, which a respawned actor keeps.
    name: String,
    actor: SavedActor,
    animation: Option<SavedAnimationCommand>,
    animating: bool,
}

/// What [`ScriptRuntime::load_persistent_actors`] did to a level.
#[derive(Debug, Default)]
pub struct RestoredPersistentActors {
    pub actions: Vec<ActorAction>,
    /// The respawned actors with their class package and export. They take
    /// part in the level's begin-play events like authored actors.
    pub spawned: Vec<(usize, Arc<str>, usize)>,
    /// Why the restore stopped early. Retail logs the failure and starts the
    /// level with the actors it had restored so far.
    pub error: Option<DispatchError>,
}

impl ScriptRuntime {
    /// The persistent actors kept for each map, by lowercase map name.
    pub fn persistent_actors(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.persistent_actors
    }

    /// Forgets every map's persistent actors, as a new game must.
    pub fn clear_persistent_actors(&mut self) {
        self.persistent_actors.clear();
    }

    /// `SAVEPACTORS`: remembers the level's `bPersistent` actors. A destroyed
    /// actor has left the level's actor list and is not written, which is how
    /// a later load knows to remove it.
    pub(in crate::world) fn save_persistent_actors(&mut self) -> DispatchResult<()> {
        let (map, stamp) = self.persistent_map()?;
        let mut candidates = self
            .actor_objects
            .keys()
            .copied()
            .filter(|&actor| !self.transient_actor(actor) && !self.destroyed.contains(&actor))
            .collect::<Vec<_>>();
        candidates.sort_unstable();
        let mut actors = Vec::new();
        for actor in candidates {
            if !self.actor_is_persistent(actor)? {
                continue;
            }
            let object = self.actor_objects[&actor].clone();
            let mut saved = self.save_actor(actor, &object, &[])?;
            // Only properties are serialized: a returning actor starts in the
            // state its begin-play events choose.
            saved.state = None;
            saved.frame = None;
            let mut instance = Vec::with_capacity(saved.instance.len());
            for (field, mut value) in std::mem::take(&mut saved.instance) {
                if self.persistent_field(&field)? && forget_object_references(&mut value) {
                    instance.push((field, value));
                }
            }
            saved.instance = instance;
            let animation = match self.animation_commands.get(&actor) {
                Some(command)
                    if command.relative_rate.is_finite() && command.tween_time.is_finite() =>
                {
                    Some(SavedAnimationCommand {
                        actor,
                        sequence: command.sequence.clone(),
                        relative_rate: command.relative_rate,
                        tween_time: command.tween_time,
                        looping: command.looping,
                        tween_only: command.tween_only,
                        root_motion: command.root_motion,
                    })
                }
                _ => None,
            };
            actors.push(SavedPersistentActor {
                name: self.runtime_object_name(actor)?,
                actor: saved,
                animation,
                animating: self.animating.contains(&actor),
            });
        }
        let bytes = write_persistent_actors(&map, stamp, &actors)?;
        self.persistent_actors.insert(map, bytes);
        Ok(())
    }

    /// Lays the persistent actors remembered for this map over the freshly
    /// registered level, before its begin-play events. Authored actors take
    /// their saved values, spawned ones are spawned again, and a persistent
    /// actor the map has but the record lacks is destroyed. A map without a
    /// record, or one whose file changed since, is left as authored.
    pub fn load_persistent_actors(&mut self) -> RestoredPersistentActors {
        let mut restored = RestoredPersistentActors::default();
        if !self.persistent_actors.is_empty() {
            restored.error = self.restore_persistent_actors(&mut restored).err();
        }
        restored
    }

    fn restore_persistent_actors(
        &mut self,
        restored: &mut RestoredPersistentActors,
    ) -> DispatchResult<()> {
        let (map, stamp) = self.persistent_map()?;
        let Some(bytes) = self.persistent_actors.get(&map) else {
            return Ok(());
        };
        let (saved_map, saved_stamp, saved_actors) = read_persistent_actors(bytes)?;
        if saved_map != map || saved_stamp != stamp {
            return Ok(());
        }
        let mut authored = BTreeMap::new();
        let mut candidates = self.actor_objects.keys().copied().collect::<Vec<_>>();
        candidates.sort_unstable();
        for actor in candidates {
            if !self.transient_actor(actor) && self.actor_is_persistent(actor)? {
                authored.insert(saved_object(&self.actor_objects[&actor])?, actor);
            }
        }
        // Retail gives up on a level without persistent actors before it
        // reads the record (`0x103ba3da`).
        if authored.is_empty() {
            return Ok(());
        }
        for saved in &saved_actors {
            let actor = if saved.actor.object.package == "<runtime>" {
                let class = self.resolve_saved_object_id(&saved.actor.class)?;
                let class = self.resolved_object(&class)?;
                let actor =
                    self.respawn_persistent_actor(&saved.name, &class, &mut restored.actions)?;
                restored.spawned.push((
                    actor,
                    Arc::clone(&class.package.summary().source),
                    class.export_index,
                ));
                actor
            } else {
                authored.remove(&saved.actor.object).ok_or_else(|| {
                    save_error("persistent actor is missing from the authored map")
                })?
            };
            self.restore_persistent_actor(actor, saved, &mut restored.actions)?;
        }
        for actor in authored.into_values() {
            let class = self.actor_classes[&actor].clone();
            let class = self.resolved_object(&class)?;
            let mut instance = self
                .instances
                .remove(&actor)
                .ok_or(DispatchError::ActiveActorContext { actor })?;
            let result =
                self.remove_actor(actor, &class, &mut instance, false, &mut restored.actions);
            self.instances.insert(actor, instance);
            result.map_err(|message| DispatchError::UnresolvedObject { message })?;
        }
        Ok(())
    }

    fn persistent_map(&self) -> DispatchResult<(String, MapStamp)> {
        let path = self
            .level_package
            .as_deref()
            .map(Path::new)
            .ok_or_else(|| save_error("persistent actors need a level"))?;
        let map = path
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or_else(|| save_error("the level has no map name"))?
            .to_ascii_lowercase();
        let metadata = std::fs::metadata(path)
            .map_err(|error| save_error(format!("could not inspect the map file: {error}")))?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_secs());
        Ok((map, (metadata.len(), modified)))
    }

    fn actor_is_persistent(&mut self, actor: usize) -> DispatchResult<bool> {
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let Some(field) = self.find_property(&class, "bPersistent", 0)? else {
            return Ok(false);
        };
        let instance = self
            .instances
            .get(&actor)
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        Ok(matches!(
            instance.get(&field),
            Some(StoredValue::Value(Value::Bool(true)))
        ))
    }

    /// Whether a property is serialized. Besides native and transient ones,
    /// retail skips `AuxAnims` by name (HP2 `Core.dll` `0x10129866`).
    fn persistent_field(&mut self, field: &SavedObject) -> DispatchResult<bool> {
        let field = self.resolve_saved_object(field)?;
        let summary = field.package.summary();
        let name = summary.name(summary.exports[field.export_index].object_name);
        if name.eq_ignore_ascii_case("AuxAnims") {
            return Ok(false);
        }
        let metadata = PropertyMetadata::decode(&field.package, field.export_index)?;
        Ok(metadata.flags & PROPERTY_UNSAVED == 0)
    }

    /// `LoadPersistentActors` spawns an actor the map lacks at the origin,
    /// without a collision test, an owner, or an instigator (`0x103ba753`).
    /// No script event reaches it: `AActor::ProcessEvent` (`0x10380690`)
    /// drops every event until the level's `bBegunPlay` is set, which happens
    /// after the persistent actors are loaded.
    fn respawn_persistent_actor(
        &mut self,
        name: &str,
        class: &ResolvedObject,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<usize> {
        let failed = |message| DispatchError::UnresolvedObject { message };
        let summary = class.package.summary();
        let class_name = summary
            .name(summary.exports[class.export_index].object_name)
            .to_owned();
        let mut instance = self.load_class_defaults(class, 0)?;
        self.set_spawn_property(
            class,
            &mut instance,
            "Tag",
            StoredValue::Name(class_name.clone()),
        )
        .map_err(failed)?;
        let level = self.level_info.ok_or(DispatchError::MissingLevelInfo)?;
        let level_object = StoredValue::Object(self.actor_objects.get(&level).cloned());
        let level_class = self.actor_classes[&level].clone();
        let level_class = self.resolved_object(&level_class)?;
        let level_instance = self
            .instances
            .get(&level)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: level })?;
        self.set_spawn_property(class, &mut instance, "Level", level_object)
            .map_err(failed)?;
        if let Some(value) = self.instance_property(&level_class, &level_instance, "XLevel")? {
            self.set_spawn_property(class, &mut instance, "XLevel", value)
                .map_err(failed)?;
        }
        let actor = self
            .register_spawned_actor(class, class_name, instance, [0.0; 3], [0; 3], actions)
            .map_err(failed)?;
        self.script_object_names.insert(actor, name.to_owned());
        Ok(actor)
    }

    fn restore_persistent_actor(
        &mut self,
        actor: usize,
        saved: &SavedPersistentActor,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<()> {
        let class_id = self.actor_classes[&actor].clone();
        if saved_object(&class_id)? != saved.actor.class {
            return Err(save_error("persistent actor class does not match the map"));
        }
        let class = self.resolved_object(&class_id)?;
        let defaults = self.load_class_defaults(&class, 0)?;
        let mut instance = self
            .instances
            .remove(&actor)
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let result = self.restore_persistent_values(saved, &defaults, &mut instance);
        // `0x103ba82d` clears `bScriptInitialized` after the properties, so
        // the level's begin-play events reach the actor again.
        let initialized = self.find_property(&class, "bScriptInitialized", 0);
        if let Ok(Some(field)) = initialized {
            instance.insert(field, StoredValue::Value(Value::Bool(false)));
        }
        self.instances.insert(actor, instance.clone());
        let changed = result?;
        match &saved.actor.timer {
            Some(timer) => {
                self.timers.insert(
                    actor,
                    ActorTimer {
                        remaining: timer.remaining,
                        rate: timer.rate,
                        looping: timer.looping,
                    },
                );
            }
            None => {
                self.timers.remove(&actor);
            }
        }
        self.refresh_tick_actor(actor, &class)?;
        self.refresh_cached_collision_actor(actor, &class, &instance)
            .map_err(|message| DispatchError::UnresolvedObject { message })?;
        actions.extend(self.saved_scene_actions(actor, &changed)?);
        if let Some(command) = &saved.animation {
            self.animation_commands.insert(
                actor,
                AnimationCommand {
                    sequence: command.sequence.clone(),
                    relative_rate: command.relative_rate,
                    tween_time: command.tween_time,
                    looping: command.looping,
                    tween_only: command.tween_only,
                    root_motion: command.root_motion,
                },
            );
            if saved.animating {
                self.animating.insert(actor);
            }
            let phase = actor_animation_phase(self, &class, &instance)?;
            actions.push(ActorAction::RestoreAnimation {
                actor,
                sequence: command.sequence.clone(),
                rate: command.relative_rate,
                tween_time: command.tween_time,
                looping: command.looping,
                tween_only: command.tween_only,
                root_motion: command.root_motion,
                phase,
            });
        }
        Ok(())
    }

    fn restore_persistent_values(
        &mut self,
        saved: &SavedPersistentActor,
        defaults: &InstanceState,
        instance: &mut InstanceState,
    ) -> DispatchResult<HashSet<ObjectId>> {
        let mut changed = HashSet::new();
        for (field, value) in &saved.actor.instance {
            let field = self.resolve_saved_object_id(field)?;
            let mut value = self.restore_stored_value(value)?;
            let current = instance.get(&field).or(defaults.get(&field));
            keep_object_references(&mut value, current);
            if current != Some(&value) {
                changed.insert(field.clone());
            }
            instance.insert(field, value);
        }
        Ok(changed)
    }
}

/// Clears the object references in a value, and reports whether anything else
/// is left to save. The file archive in HP2's `Game.exe` leaves
/// `FArchive::operator<<(UObject*&)` at the base class's version, which
/// writes nothing, while it does write names. The scripts allow for that:
/// `harry.LoadLevel` copies each character's leading actor and navigation
/// point into the name properties `PersistentLeadingActor` and
/// `PersistentNavPName`.
fn forget_object_references(value: &mut SavedValue) -> bool {
    match value {
        SavedValue::Object(_) | SavedValue::SelfObject | SavedValue::UnresolvedObject(_) => {
            *value = SavedValue::Object(None);
            false
        }
        SavedValue::Struct(fields) => {
            for (_, value) in fields {
                forget_object_references(value);
            }
            true
        }
        SavedValue::Array(values) => {
            let mut kept = values.is_empty();
            for value in values {
                kept |= forget_object_references(value);
            }
            kept
        }
        _ => true,
    }
}

/// Puts the object references an actor holds now back into a restored value,
/// which carries none.
fn keep_object_references(value: &mut StoredValue, current: Option<&StoredValue>) {
    match value {
        StoredValue::Object(_) => {
            if let Some(current) = current {
                *value = current.clone();
            }
        }
        StoredValue::Array(values) => {
            let current = match current {
                Some(StoredValue::Array(current)) => current.as_slice(),
                _ => &[],
            };
            for (index, value) in values.iter_mut().enumerate() {
                keep_object_references(value, current.get(index));
            }
        }
        StoredValue::Value(value) => {
            if let Some(StoredValue::Value(current)) = current {
                keep_plain_object_references(value, current);
            }
        }
        _ => {}
    }
}

fn keep_plain_object_references(value: &mut Value, current: &Value) {
    match (value, current) {
        (value @ Value::Object(_), current) => *value = current.clone(),
        (Value::Struct(fields), Value::Struct(current)) => {
            for (name, value) in fields {
                if let Some(current) = current.get(name) {
                    keep_plain_object_references(value, current);
                }
            }
        }
        (Value::Array(values), Value::Array(current)) => {
            for (value, current) in values.iter_mut().zip(current) {
                keep_plain_object_references(value, current);
            }
        }
        _ => {}
    }
}

fn write_persistent_actors(
    map: &str,
    stamp: MapStamp,
    actors: &[SavedPersistentActor],
) -> DispatchResult<Vec<u8>> {
    let mut writer = SaveWriter::default();
    writer.bytes(&PERSISTENT_MAGIC);
    writer.u16(PERSISTENT_VERSION);
    writer.string(map)?;
    writer.u64(stamp.0);
    writer.u64(stamp.1);
    writer.count(actors.len())?;
    for saved in actors {
        writer.string(&saved.name)?;
        write_actor(&mut writer, &saved.actor)?;
        writer.bool(saved.animation.is_some());
        if let Some(command) = &saved.animation {
            write_animation_command(&mut writer, command)?;
        }
        writer.bool(saved.animating);
    }
    if writer.bytes.len() > MAX_SAVE_BYTES {
        return Err(save_error("persistent actors exceed the 64 MiB limit"));
    }
    Ok(writer.bytes)
}

fn read_persistent_actors(
    bytes: &[u8],
) -> DispatchResult<(String, MapStamp, Vec<SavedPersistentActor>)> {
    let mut reader = SaveReader::new(bytes)?;
    if reader.take(PERSISTENT_MAGIC.len())? != PERSISTENT_MAGIC {
        return Err(save_error("file does not hold persistent actors"));
    }
    let version = reader.u16()?;
    if version != PERSISTENT_VERSION {
        return Err(save_error(format!(
            "unsupported persistent actor version {version}"
        )));
    }
    let map = reader.string()?;
    let stamp = (reader.u64()?, reader.u64()?);
    let count = reader.count()?;
    let mut actors = Vec::new();
    for _ in 0..count {
        actors.push(SavedPersistentActor {
            name: reader.string()?,
            actor: read_actor(&mut reader)?,
            animation: reader
                .bool()?
                .then(|| read_animation_command(&mut reader))
                .transpose()?,
            animating: reader.bool()?,
        });
    }
    if !reader.finished() {
        return Err(save_error("persistent actors have trailing bytes"));
    }
    Ok((map, stamp, actors))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_references_are_not_saved_and_keep_their_current_value() {
        let mut lone = SavedValue::SelfObject;
        assert!(!forget_object_references(&mut lone));
        let mut mixed = SavedValue::Struct(vec![
            ("count".to_owned(), SavedValue::Int(3)),
            ("target".to_owned(), SavedValue::SelfObject),
        ]);
        assert!(forget_object_references(&mut mixed));
        let SavedValue::Struct(fields) = &mixed else {
            unreachable!()
        };
        assert!(matches!(fields[1].1, SavedValue::Object(None)));

        let fields = |count, target| {
            StoredValue::Value(Value::Struct(
                [
                    ("count".to_owned(), Value::Int(count)),
                    ("target".to_owned(), Value::Object(target)),
                ]
                .into_iter()
                .collect(),
            ))
        };
        let mut value = fields(3, 0);
        keep_object_references(&mut value, Some(&fields(1, 7)));
        assert_eq!(value, fields(3, 7));
    }

    #[test]
    fn malformed_records_are_rejected() {
        let bytes = write_persistent_actors("hub", (1, 2), &[]).unwrap();
        let (map, stamp, actors) = read_persistent_actors(&bytes).unwrap();
        assert_eq!((map.as_str(), stamp, actors.len()), ("hub", (1, 2), 0));
        assert!(read_persistent_actors(&bytes[..bytes.len() - 1]).is_err());
        assert!(read_persistent_actors(b"OHPS").is_err());
        let mut trailing = bytes;
        trailing.push(0);
        assert!(read_persistent_actors(&trailing).is_err());
    }
}
