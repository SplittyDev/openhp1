use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluffyHeadUiState {
    pub health: f32,
    pub asleep: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BossHealthUiState {
    Voldemort(f32),
    Peeves(f32),
    Malfoy(f32),
    Fluffy([FluffyHeadUiState; 3]),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HudGameKind {
    Quidditch,
    FlyingKeys,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HudGameUiState {
    pub kind: HudGameKind,
    pub target_position: i32,
    pub catch_position: i32,
    pub grabbed: bool,
    pub grab_time: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HudWarningUiState {
    pub text: String,
    pub visible: bool,
}

/// HP2 `PlayerPawn` Lumos fields that `Render.dll` reads natively each frame
/// to reveal and fade Lumos surfaces.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlayerLumos {
    pub location: [f32; 3],
    /// `PlayerPawn.bLumosOn`.
    pub on: bool,
    /// `PlayerPawn.fLumosRadius`.
    pub radius: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerUiState {
    pub health: f32,
    pub beans: i32,
    pub stars: i32,
    pub fire_seeds: i32,
    pub cards: u8,
    pub wizard_cards: [Option<i32>; 25],
    pub max_points_per_house: i32,
    pub house_points_harry: i32,
    pub house_points_gryffindor: i32,
    pub house_points_slytherin: i32,
    pub house_points_hufflepuff: i32,
    pub house_points_ravenclaw: i32,
    pub countdown: Option<f32>,
    pub boss_health: Option<BossHealthUiState>,
    pub hud_game: Option<HudGameUiState>,
    pub warning: Option<HudWarningUiState>,
    pub letter: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerTravelState {
    properties: Vec<(String, StoredValue)>,
}

impl ScriptRuntime {
    /// Whether a travel value can cross to the next level. Retail exports
    /// travel properties as text and imports them on the new level's player
    /// by object name, so references to package objects such as classes
    /// survive (HP2's `harry.SpellBook` is a travel array of spell classes),
    /// while references to the old level's actors cannot.
    fn portable_travel_value(&self, value: &StoredValue) -> bool {
        match value {
            StoredValue::Value(value) => self.portable_value(value),
            StoredValue::Array(values) => {
                values.iter().all(|value| self.portable_travel_value(value))
            }
            StoredValue::Name(_) => true,
            StoredValue::Object(None) => true,
            StoredValue::Object(Some(object)) => self.portable_travel_object(object),
            StoredValue::UnresolvedObject(_) | StoredValue::SelfObject => false,
        }
    }

    fn portable_value(&self, value: &Value) -> bool {
        match value {
            Value::Object(0) => true,
            // Handles keep their numbers in the next level's runtime.
            Value::Object(handle) if *handle > 0 => usize::try_from(*handle - 1)
                .ok()
                .and_then(|index| self.handle_objects.get(index))
                .is_some_and(|object| self.portable_travel_object(object)),
            Value::Object(_) => false,
            Value::Struct(values) => values.values().all(|value| self.portable_value(value)),
            Value::Array(values) => values.iter().all(|value| self.portable_value(value)),
            _ => true,
        }
    }

    /// A package object outside the level: not one of the level's actors,
    /// a spawned actor, or a host object.
    fn portable_travel_object(&self, object: &ObjectId) -> bool {
        !object.package.starts_with('<')
            && self
                .level_package
                .as_deref()
                .is_none_or(|level| level != object.package.as_ref())
    }

    pub fn player_travel_state(&mut self) -> DispatchResult<PlayerTravelState> {
        let actor = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let instance = self
            .instances
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let mut properties = Vec::new();
        for property in self.class_properties_with_flags(&class, PROPERTY_TRAVEL)? {
            if let Some(value) = self.instance_property(&class, &instance, &property.name)?
                && self.portable_travel_value(&value)
            {
                properties.push((property.name, value));
            }
        }
        Ok(PlayerTravelState { properties })
    }

    /// Calls `LevelInfo.ServerTravel(url, items)` as the engine does for
    /// `LoadGame` (HP2 `Engine.dll` `0x103a2b8a`), then asks the host to travel
    /// to `url`, as a script call to `ServerTravel` does.
    pub fn server_travel(
        &mut self,
        url: &str,
        transfer_items: bool,
    ) -> DispatchResult<Vec<ActorAction>> {
        let level = self.level_info.ok_or(DispatchError::MissingLevelInfo)?;
        let accepted = self.level_takes_server_travel(level, None, None)?;
        let mut actions = self.dispatch_actor_event(
            level,
            "ServerTravel",
            &[Value::String(url.to_owned()), Value::Bool(transfer_items)],
        )?;
        if accepted {
            actions.push(ActorAction::ClientTravel {
                actor: level,
                url: url.to_owned(),
                travel_type: 0,
                transfer_items,
            });
        }
        Ok(actions)
    }

    /// Finishes a travel to `LevelInfo.NextURL` once the new level is loaded
    /// and its player logged in. `UGameEngine::Tick` calls `Browse` and then
    /// empties `NextURL` on the level it finds in `GLevel`, which by now is
    /// the new one (HP2 `Engine.dll` `0x103aa323`-`0x103aa3f1`, HP1
    /// `0x103a11ea`-`0x103a12b8`). Any travel the new level asked for while it
    /// loaded is dropped, such as the one from an exit that the arriving
    /// player's `SmartStart` lies in.
    pub fn finish_server_travel(&mut self) -> DispatchResult<()> {
        let level = self.level_info.ok_or(DispatchError::MissingLevelInfo)?;
        let class = self
            .actor_classes
            .get(&level)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: level })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&level)
            .ok_or(DispatchError::ActiveActorContext { actor: level })?;
        let result = self
            .optional_actor_string(&class, &instance, "NextURL")
            .and_then(|next_url| match next_url {
                Some(url) if !url.is_empty() => self.set_actor_value(
                    &class,
                    &mut instance,
                    "NextURL",
                    Value::String(String::new()),
                ),
                _ => Ok(()),
            });
        self.instances.insert(level, instance);
        result.map_err(|message| DispatchError::UnresolvedObject { message })
    }

    /// Whether `level`'s `LevelInfo.ServerTravel` takes a new URL. The
    /// compiled event (HP1 and HP2 `Engine.u`) stores the URL in `NextURL`
    /// only while `NextURL` is empty, and the engine travels to `NextURL`, so
    /// the first request a level receives wins and later ones do nothing.
    /// `store` writes an accepted URL to `NextURL` for callers that stand in
    /// for the script event. `current` lends the instance of the actor whose
    /// code is running when that actor is `level`.
    pub(in crate::world) fn level_takes_server_travel(
        &mut self,
        level: usize,
        current: Option<(usize, &mut InstanceState)>,
        store: Option<&str>,
    ) -> DispatchResult<bool> {
        let class = self
            .actor_classes
            .get(&level)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: level })?;
        let class = self.resolved_object(&class)?;
        let mut owned = None;
        let instance = match current {
            Some((actor, instance)) if actor == level => instance,
            _ => owned.insert(
                self.instances
                    .remove(&level)
                    .ok_or(DispatchError::ActiveActorContext { actor: level })?,
            ),
        };
        let result = (|| {
            let next_url = self.optional_actor_string(&class, instance, "NextURL")?;
            let Some(next_url) = next_url else {
                return Ok(true);
            };
            if !next_url.is_empty() {
                return Ok(false);
            }
            if let Some(url) = store {
                self.set_actor_value(&class, instance, "NextURL", Value::String(url.to_owned()))?;
            }
            Ok(true)
        })();
        if let Some(instance) = owned {
            self.instances.insert(level, instance);
        }
        result.map_err(|message: String| DispatchError::UnresolvedObject { message })
    }

    /// Runs the part of `ULevel::SpawnPlayActor` that follows `SetPlayer`
    /// (HP1 and HP2 `Engine.dll`; HP2 `0x103b215c`-`0x103b2a95`): the
    /// player's `TravelPreAccept`, the travel import, `GameInfo`'s
    /// `AcceptInventory`, the player's `TravelPostAccept`, and `GameInfo`'s
    /// `PostLogin`. Travelled inventory, whose own `TravelPreAccept` and
    /// `TravelPostAccept` retail sends around `AcceptInventory`, does not
    /// cross maps yet.
    pub fn finish_player_login(
        &mut self,
        travel: Option<&PlayerTravelState>,
    ) -> DispatchResult<Vec<ActorAction>> {
        let player = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let mut actions = self.dispatch_player_event("TravelPreAccept", &[])?;
        if let Some(travel) = travel {
            self.restore_player_travel_state(travel)?;
        }
        let player_handle = self.object_handle(
            self.actor_objects
                .get(&player)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor: player })?,
        )?;
        let game = self.game_info_actor()?;
        if let Some(game) = game {
            actions.extend(self.dispatch_actor_event(
                game,
                "AcceptInventory",
                &[Value::Object(player_handle)],
            )?);
        }
        actions.extend(self.dispatch_player_event("TravelPostAccept", &[])?);
        if let Some(game) = game {
            actions.extend(self.dispatch_actor_event(
                game,
                "PostLogin",
                &[Value::Object(player_handle)],
            )?);
        }
        Ok(actions)
    }

    fn game_info_actor(&mut self) -> DispatchResult<Option<usize>> {
        let level = self.level_info.ok_or(DispatchError::MissingLevelInfo)?;
        let class = self
            .actor_classes
            .get(&level)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: level })?;
        let class = self.resolved_object(&class)?;
        let instance = self
            .instances
            .get(&level)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: level })?;
        let game = self
            .actor_object(&class, &instance, "Game")
            .map_err(|message| DispatchError::UnresolvedObject { message })?;
        Ok(game.and_then(|game| self.object_actors.get(&game).copied()))
    }

    fn dispatch_actor_event(
        &mut self,
        actor: usize,
        event: &str,
        arguments: &[Value],
    ) -> DispatchResult<Vec<ActorAction>> {
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        self.dispatch_event_with_arguments(
            actor,
            Path::new(class.package.as_ref()),
            class.export_index,
            event,
            arguments,
        )
    }

    pub fn restore_player_travel_state(
        &mut self,
        travel: &PlayerTravelState,
    ) -> DispatchResult<()> {
        let actor = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let targets = self.class_properties_with_flags(&class, PROPERTY_TRAVEL)?;
        let instance = self
            .instances
            .get_mut(&actor)
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        for property in targets {
            if let Some((_, value)) = travel
                .properties
                .iter()
                .find(|(source, _)| source.eq_ignore_ascii_case(&property.name))
            {
                instance.insert(property.field, value.clone());
            }
        }
        Ok(())
    }

    /// Reads the player's Lumos fields, or `None` when the player class does
    /// not declare them (HP1's `PlayerPawn` has neither).
    pub fn player_lumos(&mut self) -> DispatchResult<Option<PlayerLumos>> {
        let Some(actor) = self.player_actor else {
            return Ok(None);
        };
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let instance = self
            .instances
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let on = match self.instance_property(&class, &instance, "bLumosOn")? {
            Some(StoredValue::Value(Value::Bool(on))) => on,
            _ => return Ok(None),
        };
        let radius = match self.instance_property(&class, &instance, "fLumosRadius")? {
            Some(StoredValue::Value(Value::Float(radius))) => radius,
            _ => return Ok(None),
        };
        let location = self
            .actor_vector(&class, &instance, "Location")
            .map_err(|message| DispatchError::UnresolvedObject { message })?;
        Ok(Some(PlayerLumos {
            location,
            on,
            radius,
        }))
    }

    pub fn player_ui_state(&mut self) -> DispatchResult<PlayerUiState> {
        let actor = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let instance = self
            .instances
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let mut property = |name: &str| {
            self.instance_property(&class, &instance, name)?
                .ok_or_else(|| DispatchError::UnresolvedObject {
                    message: format!("player has no {name} property"),
                })
        };
        let life = match property("lifePotions")? {
            StoredValue::Value(Value::Float(value)) => value,
            value => {
                return Err(DispatchError::UnresolvedObject {
                    message: format!("player lifePotions is {value:?}"),
                });
            }
        };
        let max_life = match property("MaxLifePotions")? {
            StoredValue::Value(Value::Float(value)) => value,
            value => {
                return Err(DispatchError::UnresolvedObject {
                    message: format!("player MaxLifePotions is {value:?}"),
                });
            }
        };
        let mut wizard_cards = [None; 25];
        match property("WizardCards")? {
            StoredValue::Array(cards) => {
                for (slot, card) in wizard_cards.iter_mut().zip(cards) {
                    let StoredValue::Value(Value::Struct(fields)) = card else {
                        continue;
                    };
                    let has_card = fields.iter().any(|(name, value)| {
                        name.eq_ignore_ascii_case("bHasCard") && matches!(value, Value::Bool(true))
                    });
                    if has_card {
                        *slot = fields.iter().find_map(|(name, value)| {
                            (name.eq_ignore_ascii_case("ID"))
                                .then_some(value)
                                .and_then(|value| match value {
                                    Value::Int(id) => Some(*id),
                                    _ => None,
                                })
                        });
                    }
                }
            }
            value => {
                return Err(DispatchError::UnresolvedObject {
                    message: format!("player WizardCards is {value:?}"),
                });
            }
        };
        let mut integer = |name: &str| match property(name)? {
            StoredValue::Value(Value::Int(value)) => Ok(value),
            value => Err(DispatchError::UnresolvedObject {
                message: format!("player {name} is {value:?}"),
            }),
        };
        Ok(PlayerUiState {
            health: if max_life > 0.0 {
                (life / max_life).clamp(0.0, 1.0)
            } else {
                0.0
            },
            beans: integer("numBeans")?,
            stars: integer("numStars")?,
            fire_seeds: integer("iFireSeedCount")?,
            cards: wizard_cards.iter().flatten().count() as u8,
            wizard_cards,
            max_points_per_house: integer("maxPointsPerHouse")?,
            house_points_harry: integer("numHousePointsHarry")?,
            house_points_gryffindor: integer("numHousePointsGryffindor")?,
            house_points_slytherin: integer("numHousePointsSlytherin")?,
            house_points_hufflepuff: integer("numHousePointsHufflepuff")?,
            house_points_ravenclaw: integer("numHousePointsRavenclaw")?,
            countdown: self.player_countdown(&class, &instance)?,
            boss_health: self.player_boss_health(&class, &instance)?,
            hud_game: self.player_hud_game(&class, &instance)?,
            warning: self.player_warning(&class, &instance)?,
            letter: self.player_letter(&class, &instance)?,
        })
    }

    fn player_hud_game(
        &mut self,
        player_class: &ResolvedObject,
        player: &InstanceState,
    ) -> DispatchResult<Option<HudGameUiState>> {
        let Some(hud) = self
            .actor_object(player_class, player, "myHUD")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(None);
        };
        let Some(hud) = self.object_actors.get(&hud).copied() else {
            return Ok(None);
        };
        let hud_class = self
            .actor_classes
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: hud })?;
        let hud_class = self.resolved_object(&hud_class)?;
        let hud_instance = self
            .instances
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: hud })?;
        if !matches!(
            self.instance_property(&hud_class, &hud_instance, "bPlayQHUDGame")?,
            Some(StoredValue::Value(Value::Bool(true)))
        ) {
            return Ok(None);
        }
        let Some(game) = self
            .actor_object(&hud_class, &hud_instance, "QHUDGame")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(None);
        };
        let Some(game) = self.object_actors.get(&game).copied() else {
            return Ok(None);
        };
        if self.destroyed.contains(&game) {
            return Ok(None);
        }
        let game_class = self
            .actor_classes
            .get(&game)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: game })?;
        let game_class = self.resolved_object(&game_class)?;
        let game_instance = self
            .instances
            .get(&game)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: game })?;
        let integer = |runtime: &mut Self, name: &str| match runtime.instance_property(
            &game_class,
            &game_instance,
            name,
        )? {
            Some(StoredValue::Value(Value::Int(value))) => Ok(value),
            value => Err(DispatchError::UnresolvedObject {
                message: format!("HUD game {name} is {value:?}"),
            }),
        };
        let kind = match self.instance_property(&hud_class, &hud_instance, "HUDGameType")? {
            Some(StoredValue::Value(Value::Byte(0))) => HudGameKind::Quidditch,
            Some(StoredValue::Value(Value::Byte(_))) => HudGameKind::FlyingKeys,
            value => {
                return Err(DispatchError::UnresolvedObject {
                    message: format!("HUD game type is {value:?}"),
                });
            }
        };
        let grabbed = matches!(
            self.instance_property(&game_class, &game_instance, "bGrabbed")?,
            Some(StoredValue::Value(Value::Bool(true)))
        );
        Ok(Some(HudGameUiState {
            kind,
            target_position: integer(self, "iTargetPos")?,
            catch_position: integer(self, "iCatchPos")?,
            grabbed,
            grab_time: self
                .numeric_property(&game_class, &game_instance, "fGrabTime")?
                .unwrap_or(0.0),
        }))
    }

    fn player_countdown(
        &mut self,
        player_class: &ResolvedObject,
        player: &InstanceState,
    ) -> DispatchResult<Option<f32>> {
        let Some(hud) = self
            .actor_object(player_class, player, "myHUD")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(None);
        };
        let Some(hud) = self.object_actors.get(&hud).copied() else {
            return Ok(None);
        };
        let hud_class = self
            .actor_classes
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: hud })?;
        let hud_class = self.resolved_object(&hud_class)?;
        let hud_instance = self
            .instances
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: hud })?;
        if !matches!(
            self.instance_property(&hud_class, &hud_instance, "bCountingDown")?,
            Some(StoredValue::Value(Value::Bool(true)))
        ) {
            return Ok(None);
        }
        let (Some(remaining), Some(start)) = (
            self.numeric_property(&hud_class, &hud_instance, "fCountdownTime")?,
            self.numeric_property(&hud_class, &hud_instance, "fStartCountdown")?,
        ) else {
            return Ok(None);
        };
        Ok((start > 0.0).then(|| normalized_health(remaining / start)))
    }

    fn player_boss_health(
        &mut self,
        player_class: &ResolvedObject,
        player: &InstanceState,
    ) -> DispatchResult<Option<BossHealthUiState>> {
        let Some(target) = self
            .actor_object(player_class, player, "BossTarget")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(None);
        };
        let Some(target) = self.object_actors.get(&target).copied() else {
            return Ok(None);
        };
        if self.destroyed.contains(&target) {
            return Ok(None);
        }
        let target_class = self
            .actor_classes
            .get(&target)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: target })?;
        let target_class = self.resolved_object(&target_class)?;
        let target_instance = self
            .instances
            .get(&target)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: target })?;

        if self.class_has_name(&target_class, "Fluffy")? {
            return self
                .fluffy_health(&target_class, &target_instance)
                .map(|health| health.map(BossHealthUiState::Fluffy));
        }
        if self.class_has_name(&target_class, "BaseBossQuirrel")? {
            return Ok(self
                .numeric_property(&target_class, &target_instance, "Health")?
                .map(|health| BossHealthUiState::Voldemort(normalized_health(health / 80.0))));
        }
        if self.class_has_name(&target_class, "Peeves")? {
            return Ok(self
                .numeric_property(&target_class, &target_instance, "hitCount")?
                .map(|hits| BossHealthUiState::Peeves(normalized_health(hits / 4.0))));
        }
        if self.class_has_name(&target_class, "BroomDraco")? {
            let (Some(hits), Some(total)) = (
                self.numeric_property(&target_class, &target_instance, "Bumps")?,
                self.numeric_property(&target_class, &target_instance, "BumpsToWin")?,
            ) else {
                return Ok(None);
            };
            return Ok((total > 0.0)
                .then(|| BossHealthUiState::Malfoy(normalized_health((total - hits) / total))));
        }
        if self.class_has_name(&target_class, "BossRailMove")? {
            let (Some(hits), Some(total)) = (
                self.numeric_property(&target_class, &target_instance, "iNumHits")?,
                self.numeric_property(&target_class, &target_instance, "iNumHitsToBeat")?,
            ) else {
                return Ok(None);
            };
            return Ok((total > 0.0)
                .then(|| BossHealthUiState::Malfoy(normalized_health((total - hits) / total))));
        }
        Ok(None)
    }

    fn fluffy_health(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
    ) -> DispatchResult<Option<[FluffyHeadUiState; 3]>> {
        let Some(StoredValue::Array(heads)) = self.instance_property(class, instance, "Heads")?
        else {
            return Ok(None);
        };
        let mut health = Vec::with_capacity(3);
        for index in [2, 1, 0] {
            let Some(StoredValue::Object(Some(head))) = heads.get(index) else {
                return Ok(None);
            };
            let Some(head) = self.object_actors.get(head).copied() else {
                return Ok(None);
            };
            let head_class = self
                .actor_classes
                .get(&head)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor: head })?;
            let head_class = self.resolved_object(&head_class)?;
            let head_instance = self
                .instances
                .get(&head)
                .cloned()
                .ok_or(DispatchError::ActiveActorContext { actor: head })?;
            let asleep = matches!(
                self.instance_property(&head_class, &head_instance, "bSleeping")?,
                Some(StoredValue::Value(Value::Bool(true)))
            );
            let (Some(timer), Some(duration)) = (
                self.numeric_property(&head_class, &head_instance, "_Timer")?,
                self.numeric_property(
                    &head_class,
                    &head_instance,
                    if asleep { "SleepTime" } else { "ListenTime" },
                )?,
            ) else {
                return Ok(None);
            };
            health.push(FluffyHeadUiState {
                health: normalized_health(timer / duration),
                asleep,
            });
        }
        Ok(health.try_into().ok())
    }

    fn numeric_property(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &str,
    ) -> DispatchResult<Option<f32>> {
        Ok(match self.instance_property(class, instance, name)? {
            Some(StoredValue::Value(Value::Byte(value))) => Some(f32::from(value)),
            Some(StoredValue::Value(Value::Int(value))) => Some(value as f32),
            Some(StoredValue::Value(Value::Float(value))) => Some(value),
            _ => None,
        })
    }

    fn player_letter(
        &mut self,
        player_class: &ResolvedObject,
        player: &InstanceState,
    ) -> DispatchResult<Option<String>> {
        let Some(hud) = self
            .actor_object(player_class, player, "myHUD")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(None);
        };
        let Some(hud) = self.object_actors.get(&hud).copied() else {
            return Ok(None);
        };
        let hud_class = self
            .actor_classes
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: hud })?;
        let hud_class = self.resolved_object(&hud_class)?;
        let hud_instance = self
            .instances
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: hud })?;
        let Some(popup) = self
            .actor_object(&hud_class, &hud_instance, "curPopup")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(None);
        };
        let Some(popup) = self.object_actors.get(&popup).copied() else {
            return Ok(None);
        };
        if self.destroyed.contains(&popup) {
            return Ok(None);
        }
        let popup_class = self
            .actor_classes
            .get(&popup)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: popup })?;
        let popup_class = self.resolved_object(&popup_class)?;
        if !self.class_has_name(&popup_class, "hedLetter")? {
            return Ok(None);
        }
        let popup_instance = self
            .instances
            .get(&popup)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: popup })?;
        let Some(StoredValue::Value(Value::String(key))) =
            self.instance_property(&popup_class, &popup_instance, "textName")?
        else {
            return Ok(None);
        };
        Ok(Some(self.packages.localize("Pickup", "all", &key)))
    }

    fn player_warning(
        &mut self,
        player_class: &ResolvedObject,
        player: &InstanceState,
    ) -> DispatchResult<Option<HudWarningUiState>> {
        let Some(hud) = self
            .actor_object(player_class, player, "myHUD")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(None);
        };
        let Some(hud) = self.object_actors.get(&hud).copied() else {
            return Ok(None);
        };
        let hud_class = self
            .actor_classes
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: hud })?;
        let hud_class = self.resolved_object(&hud_class)?;
        let hud_instance = self
            .instances
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: hud })?;
        let Some(popup) = self
            .actor_object(&hud_class, &hud_instance, "curPopup")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(None);
        };
        let Some(popup) = self.object_actors.get(&popup).copied() else {
            return Ok(None);
        };
        if self.destroyed.contains(&popup) {
            return Ok(None);
        }
        let popup_class = self
            .actor_classes
            .get(&popup)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: popup })?;
        let popup_class = self.resolved_object(&popup_class)?;
        if !self.class_has_name(&popup_class, "baseWarning")? {
            return Ok(None);
        }
        let popup_instance = self
            .instances
            .get(&popup)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: popup })?;
        let Some(StoredValue::Value(Value::String(text))) =
            self.instance_property(&popup_class, &popup_instance, "DisplayText")?
        else {
            return Ok(None);
        };
        let visible = matches!(
            self.instance_property(&popup_class, &popup_instance, "bShow")?,
            Some(StoredValue::Value(Value::Bool(true)))
        );
        Ok(Some(HudWarningUiState { text, visible }))
    }

    pub fn initialize_player_hud(&mut self) -> DispatchResult<Vec<ActorAction>> {
        let player = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class = self
            .actor_classes
            .get(&player)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: player })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&player)
            .ok_or(DispatchError::ActiveActorContext { actor: player })?;
        let mut actions = Vec::new();
        let result = (|| {
            if self
                .actor_object(&class, &instance, "myHUD")
                .map_err(|message| DispatchError::UnresolvedObject { message })?
                .is_some()
            {
                return Ok(());
            }
            let Some(hud_type) = self
                .actor_object(&class, &instance, "HUDType")
                .map_err(|message| DispatchError::UnresolvedObject { message })?
            else {
                return Ok(());
            };

            // UE1's renderer invokes PlayerPawn.PreRender, which lazily spawns
            // HUDType. OpenHP1's local game host calls this after Possess and
            // before the first world tick.
            let hud_type = self.object_handle(hud_type)?;
            let hud = self
                .spawn_actor(
                    player,
                    &class,
                    &class.package,
                    &[Value::Object(hud_type), Value::Object(-1)],
                    &mut instance,
                    &mut actions,
                )
                .map_err(|message| DispatchError::UnresolvedObject { message })?;
            let hud = match hud {
                Value::Object(0) | Value::None => None,
                Value::Object(handle) => Some(self.object_for_handle(handle)?),
                value => {
                    return Err(DispatchError::UnresolvedObject {
                        message: format!("HUD spawn returned {}", value.kind()),
                    });
                }
            };
            self.set_actor_stored(&class, &mut instance, "myHUD", StoredValue::Object(hud))
                .map_err(|message| DispatchError::UnresolvedObject { message })
        })();
        self.instances.insert(player, instance);
        result?;
        Ok(actions)
    }

    /// Mirrors the `QuidHud.PostRender` lifecycle that UE1's renderer runs once
    /// per presented frame. The shipped HUD game actor retains its compiled
    /// `Tick`, `Grab`, popup, and destruction behavior.
    pub fn update_player_hud_game(&mut self) -> DispatchResult<Vec<ActorAction>> {
        let player = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let player_class = self
            .actor_classes
            .get(&player)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: player })?;
        let player_class = self.resolved_object(&player_class)?;
        let player_instance = self
            .instances
            .get(&player)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: player })?;
        let Some(hud_object) = self
            .actor_object(&player_class, &player_instance, "myHUD")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(Vec::new());
        };
        let Some(hud) = self.object_actors.get(&hud_object).copied() else {
            return Ok(Vec::new());
        };
        let hud_class_id = self
            .actor_classes
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: hud })?;
        let hud_class = self.resolved_object(&hud_class_id)?;
        // This mirrors HPMenu.QuidHud.PostRender. Other HUD classes, such as
        // HP2's, declare their own bPlayQHUDGame with different rules.
        if self.packages.package_path("HPMenu").is_none() {
            return Ok(Vec::new());
        }
        let Some(quid_hud) = self.packages.find_object("HPMenu.QuidHud", "Class")? else {
            return Ok(Vec::new());
        };
        let hud_class_for_test = self.resolved_object(&hud_class_id)?;
        if !self.class_is_a(hud_class_for_test, &quid_hud)? {
            return Ok(Vec::new());
        }
        let hud_instance = self
            .instances
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: hud })?;
        let Some(StoredValue::Value(Value::Bool(enabled))) =
            self.instance_property(&hud_class, &hud_instance, "bPlayQHUDGame")?
        else {
            return Ok(Vec::new());
        };
        let game_object = self
            .actor_object(&hud_class, &hud_instance, "QHUDGame")
            .map_err(|message| DispatchError::UnresolvedObject { message })?;
        let game_actor = game_object
            .as_ref()
            .and_then(|object| self.object_actors.get(object))
            .copied();
        let live_game = game_actor.filter(|actor| !self.destroyed.contains(actor));

        if enabled && live_game.is_some() {
            return Ok(Vec::new());
        }

        let mut actions = Vec::new();
        if enabled {
            let game_type =
                match self.instance_property(&hud_class, &hud_instance, "HUDGameType")? {
                    Some(StoredValue::Value(Value::Byte(0))) => "SetQuidditchMatch",
                    Some(StoredValue::Value(Value::Byte(_))) => "SetFlyingKeys",
                    value => {
                        return Err(DispatchError::UnresolvedObject {
                            message: format!("HUD game type is {value:?}"),
                        });
                    }
                };
            let game_class = self
                .packages
                .find_object("HPBase.baseQHudGame", "Class")?
                .ok_or_else(|| DispatchError::UnresolvedObject {
                    message: "HPBase.baseQHudGame is missing".to_owned(),
                })?;
            let game_class_handle =
                self.object_handle(object_id(&game_class.package, game_class.export_index))?;
            let mut hud_instance = self
                .instances
                .remove(&hud)
                .ok_or(DispatchError::ActiveActorContext { actor: hud })?;
            let spawn_result = (|| {
                let spawned = self
                    .spawn_actor(
                        hud,
                        &hud_class,
                        &hud_class.package,
                        &[Value::Object(game_class_handle)],
                        &mut hud_instance,
                        &mut actions,
                    )
                    .map_err(|message| DispatchError::UnresolvedObject { message })?;
                let game_object = match spawned {
                    Value::Object(0) | Value::None => None,
                    Value::Object(handle) => Some(self.object_for_handle(handle)?),
                    value => {
                        return Err(DispatchError::UnresolvedObject {
                            message: format!("HUD game spawn returned {}", value.kind()),
                        });
                    }
                };
                self.set_actor_stored(
                    &hud_class,
                    &mut hud_instance,
                    "QHUDGame",
                    StoredValue::Object(game_object.clone()),
                )
                .map_err(|message| DispatchError::UnresolvedObject { message })?;
                Ok(game_object)
            })();
            self.instances.insert(hud, hud_instance);
            let game_object = spawn_result?;

            let Some(game_object) = game_object else {
                return Ok(actions);
            };
            let game = self
                .object_actors
                .get(&game_object)
                .copied()
                .ok_or_else(|| DispatchError::UnresolvedObject {
                    message: "spawned HUD game has no actor".to_owned(),
                })?;
            let game_class_id = self
                .actor_classes
                .get(&game)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor: game })?;
            let game_class = self.resolved_object(&game_class_id)?;
            let mut game_instance = self
                .instances
                .remove(&game)
                .ok_or(DispatchError::ActiveActorContext { actor: game })?;
            let set_player_result = self.set_actor_stored(
                &game_class,
                &mut game_instance,
                "Player",
                StoredValue::Object(Some(
                    self.actor_objects
                        .get(&player)
                        .cloned()
                        .ok_or(DispatchError::UnregisteredActor { actor: player })?,
                )),
            );
            self.instances.insert(game, game_instance);
            set_player_result.map_err(|message| DispatchError::UnresolvedObject { message })?;
            self.call_other_actor_event(game, game_type, Vec::new(), &mut actions)
                .map_err(|message| DispatchError::UnresolvedObject { message })?;
            return Ok(actions);
        }

        if let Some(game) = live_game {
            let game_class_id = self
                .actor_classes
                .get(&game)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor: game })?;
            let game_class = self.resolved_object(&game_class_id)?;
            let mut game_instance = self
                .instances
                .remove(&game)
                .ok_or(DispatchError::ActiveActorContext { actor: game })?;
            let result = self.destroy_actor(game, &game_class, &mut game_instance, &mut actions);
            self.instances.insert(game, game_instance);
            result.map_err(|message| DispatchError::UnresolvedObject { message })?;
        }
        if game_object.is_some() {
            let mut hud_instance = self
                .instances
                .remove(&hud)
                .ok_or(DispatchError::ActiveActorContext { actor: hud })?;
            let clear_result = self.set_actor_stored(
                &hud_class,
                &mut hud_instance,
                "QHUDGame",
                StoredValue::Object(None),
            );
            self.instances.insert(hud, hud_instance);
            clear_result.map_err(|message| DispatchError::UnresolvedObject { message })?;
        }
        Ok(actions)
    }

    pub fn set_player_view_target_class(
        &mut self,
        class_name: &str,
    ) -> DispatchResult<Option<usize>> {
        let player = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let mut actors = self.actor_classes.keys().copied().collect::<Vec<_>>();
        actors.sort_unstable();
        let mut target = None;
        for actor in actors {
            if actor == player || self.destroyed.contains(&actor) {
                continue;
            }
            let class = self
                .actor_classes
                .get(&actor)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor })?;
            let class = self.resolved_object(&class)?;
            if self.class_has_name(&class, class_name)? {
                target = Some(actor);
                break;
            }
        }
        let Some(target) = target else {
            return Ok(None);
        };
        let target_object = self
            .actor_objects
            .get(&target)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: target })?;
        self.set_player_view_target(Some(target_object))?;
        Ok(Some(target))
    }

    pub fn clear_player_view_target(&mut self) -> DispatchResult<()> {
        self.set_player_view_target(None)
    }

    /// The current state of any actor, for inspection tools.
    pub fn actor_state_name(&self, actor: usize) -> Option<&str> {
        self.actor_states.get(&actor)?.as_deref()
    }

    pub fn player_state_name(&self) -> Option<&str> {
        self.player_actor
            .and_then(|actor| self.actor_states.get(&actor))
            .and_then(|state| state.as_deref())
    }

    pub fn skip_active_cutscene(&mut self) -> DispatchResult<Option<Vec<ActorAction>>> {
        let player = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let player_class = self
            .actor_classes
            .get(&player)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: player })?;
        let player_class = self.resolved_object(&player_class)?;
        let player_instance = self
            .instances
            .get(&player)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: player })?;
        let Some(hud_object) = self
            .actor_object(&player_class, &player_instance, "myHUD")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(None);
        };
        let Some(hud) = self.object_actors.get(&hud_object).copied() else {
            return Ok(None);
        };
        let hud_class = self
            .actor_classes
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: hud })?;
        let hud_class = self.resolved_object(&hud_class)?;
        let hud_instance = self
            .instances
            .get(&hud)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: hud })?;
        let Some(cutscene_object) = self
            .actor_object(&hud_class, &hud_instance, "curCutScene")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(None);
        };
        let Some(cutscene) = self.object_actors.get(&cutscene_object).copied() else {
            return Ok(None);
        };
        let class = self
            .actor_classes
            .get(&cutscene)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: cutscene })?;
        self.dispatch_event(
            cutscene,
            Path::new(class.package.as_ref()),
            class.export_index,
            "CutSkip",
        )
        .map(Some)
    }

    pub fn cutscene_camera_transition_active(&mut self) -> DispatchResult<bool> {
        let player = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let player_class = self
            .actor_classes
            .get(&player)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: player })?;
        let player_class = self.resolved_object(&player_class)?;
        let player_instance = self
            .instances
            .get(&player)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: player })?;
        let Some(camera_object) = self
            .actor_object(&player_class, &player_instance, "ViewTarget")
            .map_err(|message| DispatchError::UnresolvedObject { message })?
        else {
            return Ok(false);
        };
        let Some(camera) = self.object_actors.get(&camera_object).copied() else {
            return Ok(false);
        };
        let camera_class = self
            .actor_classes
            .get(&camera)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: camera })?;
        let camera_class = self.resolved_object(&camera_class)?;
        if !self.class_has_name(&camera_class, "BaseCam")? {
            return Ok(false);
        }
        let camera_instance = self
            .instances
            .get(&camera)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor: camera })?;
        let tracking_point =
            self.instance_property(&camera_class, &camera_instance, "TrackingPoint")?;
        Ok(cutscene_camera_is_moving(
            self.actor_states
                .get(&camera)
                .and_then(|state| state.as_deref()),
            tracking_point.as_ref(),
        ))
    }

    pub fn complete_active_spell_lesson(&mut self) -> DispatchResult<Vec<ActorAction>> {
        if !self
            .player_state_name()
            .is_some_and(|state| state.eq_ignore_ascii_case("SpellLearning"))
        {
            return Ok(Vec::new());
        }
        let mut actors = self.actor_classes.keys().copied().collect::<Vec<_>>();
        actors.sort_unstable();
        for actor in actors {
            if self.destroyed.contains(&actor) {
                continue;
            }
            let class_id = self
                .actor_classes
                .get(&actor)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor })?;
            let class = self.resolved_object(&class_id)?;
            if !self.class_has_name(&class, "SpellLearnTrigger")? {
                continue;
            }
            let instance = self
                .instances
                .get(&actor)
                .cloned()
                .ok_or(DispatchError::ActiveActorContext { actor })?;
            let Some(lesson_player) = self
                .actor_object(&class, &instance, "Player")
                .map_err(|message| DispatchError::UnresolvedObject { message })?
            else {
                continue;
            };
            if self.object_actors.get(&lesson_player).copied() == self.player_actor {
                return self.complete_spell_lesson(actor, &class, instance);
            }
        }
        Ok(Vec::new())
    }

    pub fn complete_active_wizard_card_pickup(&mut self) -> DispatchResult<Vec<ActorAction>> {
        if !self
            .player_state_name()
            .is_some_and(|state| state.eq_ignore_ascii_case("PickingUpWizardCard"))
        {
            return Ok(Vec::new());
        }

        let mut actions = Vec::new();
        let mut actors = self.actor_classes.keys().copied().collect::<Vec<_>>();
        actors.sort_unstable();
        for actor in actors {
            if self.destroyed.contains(&actor)
                || !self
                    .actor_states
                    .get(&actor)
                    .and_then(|state| state.as_deref())
                    .is_some_and(|state| state.eq_ignore_ascii_case("Rising"))
            {
                continue;
            }
            let class_id = self
                .actor_classes
                .get(&actor)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor })?;
            let class = self.resolved_object(&class_id)?;
            if !self.class_has_name(&class, "WizzardCardIcon")? {
                continue;
            }
            let mut instance = self
                .instances
                .remove(&actor)
                .ok_or(DispatchError::ActiveActorContext { actor })?;
            let result = (|| {
                for name in ["fTimeToTargetPoint", "fTimeToWait"] {
                    self.set_actor_value(&class, &mut instance, name, Value::Float(0.0))?;
                }
                Ok(())
            })();
            self.instances.insert(actor, instance);
            result.map_err(|message| DispatchError::UnresolvedObject { message })?;
            actions.extend(self.dispatch_event_with_arguments(
                actor,
                Path::new(class.package.summary().source.as_ref()),
                class.export_index,
                "Tick",
                &[Value::Float(0.0)],
            )?);
        }
        actions.extend(self.dispatch_player_event("EndPickup", &[])?);
        Ok(actions)
    }

    fn complete_spell_lesson(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        mut instance: InstanceState,
    ) -> DispatchResult<Vec<ActorAction>> {
        let points = self.instance_property(class, &instance, "iNumHousePoints")?;
        let (before_final_round, total) =
            spell_lesson_points(points.as_ref()).map_err(|message| {
                DispatchError::UnresolvedObject {
                    message: format!("spell lesson score is invalid: {message}"),
                }
            })?;
        for (name, value) in [
            ("LessonLevel", Value::Int(4)),
            ("TotalHousePointScore", Value::Int(total)),
        ] {
            self.set_actor_value(class, &mut instance, name, value)
                .map_err(|message| DispatchError::UnresolvedObject { message })?;
        }
        self.instances.insert(actor, instance);

        let player = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let player_class = self
            .actor_classes
            .get(&player)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: player })?;
        let player_class = self.resolved_object(&player_class)?;
        let mut player_instance = self
            .instances
            .remove(&player)
            .ok_or(DispatchError::ActiveActorContext { actor: player })?;
        let result = (|| {
            self.set_actor_value(
                &player_class,
                &mut player_instance,
                "iLevelReached",
                Value::Int(4),
            )?;
            self.set_actor_value(
                &player_class,
                &mut player_instance,
                "iLessonPoints",
                Value::Int(total),
            )
        })();
        self.instances.insert(player, player_instance);
        result.map_err(|message| DispatchError::UnresolvedObject { message })?;

        let mut actions =
            self.dispatch_player_event("AddHousePoints", &[Value::Int(before_final_round)])?;
        let mut instance = self
            .instances
            .remove(&actor)
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let result = self.destroy_actor(actor, class, &mut instance, &mut actions);
        self.instances.insert(actor, instance);
        result.map_err(|message| DispatchError::UnresolvedObject { message })?;
        Ok(actions)
    }

    pub fn take_player_music(&mut self) -> DispatchResult<Option<PlayerMusic>> {
        let actor = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&actor)
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let result = (|| {
            let transition = self
                .actor_byte(&class, &instance, "Transition")
                .map_err(|message| DispatchError::UnresolvedObject { message })?;
            if transition == 0 {
                return Ok(None);
            }
            let song = self
                .actor_object(&class, &instance, "Song")
                .map_err(|message| DispatchError::UnresolvedObject { message })?;
            let section = self
                .actor_byte(&class, &instance, "SongSection")
                .map_err(|message| DispatchError::UnresolvedObject { message })?;
            self.set_actor_stored(
                &class,
                &mut instance,
                "Transition",
                StoredValue::Value(Value::Byte(0)),
            )
            .map_err(|message| DispatchError::UnresolvedObject { message })?;
            let clip = song
                .map(|song| {
                    let song = self.resolved_object(&song)?;
                    AudioClip::decode(&song.package, song.export_index).map_err(|error| {
                        DispatchError::UnresolvedObject {
                            message: error.to_string(),
                        }
                    })
                })
                .transpose()?;
            Ok(Some(PlayerMusic {
                clip,
                section,
                transition,
            }))
        })();
        self.instances.insert(actor, instance);
        result
    }

    fn set_player_view_target(&mut self, target: Option<ObjectId>) -> DispatchResult<()> {
        let player = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class = self
            .actor_classes
            .get(&player)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: player })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&player)
            .ok_or(DispatchError::ActiveActorContext { actor: player })?;
        let result = self
            .set_actor_stored(
                &class,
                &mut instance,
                "ViewTarget",
                StoredValue::Object(target),
            )
            .map_err(|message| DispatchError::InvalidPlayerView { message });
        self.instances.insert(player, instance);
        result
    }

    /// Record whether the viewport holds `key`, an `EInputKey` value, for
    /// HP2's `GetCurrentKeyState`. Values above 254 are ignored.
    pub fn set_key_down(&mut self, key: u8, down: bool) {
        if let Some(state) = self.keys_down.get_mut(usize::from(key)) {
            *state = down;
        }
    }

    /// UInput's key-down entry for `key`, clamped to 0..=254 as HP2's
    /// `execGetCurrentKeyState` does.
    pub(crate) fn key_down(&self, key: u8) -> bool {
        self.keys_down[usize::from(key).min(INPUT_KEY_COUNT - 1)]
    }

    /// Sets the player's `Button` input bytes: 1 for each named button a
    /// held key's binding sets, 0 for the others, as `UInput` executes the
    /// `Button` command. Buttons the player class does not declare as byte
    /// properties are ignored. Call before [`Self::set_player_input`], whose
    /// explicit fields take precedence.
    pub fn set_input_buttons(&mut self, buttons: &[(String, bool)]) -> DispatchResult<()> {
        let Some(actor) = self.player_actor else {
            return Ok(());
        };
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let mut fields = Vec::new();
        for (name, down) in buttons {
            let Some(field) = self.find_property(&class, name, 0)? else {
                continue;
            };
            let property = self.resolved_object(&field)?;
            let summary = property.package.summary();
            let is_byte = summary
                .object_name(summary.exports[property.export_index].class)
                .is_some_and(|class| class.eq_ignore_ascii_case("ByteProperty"));
            if is_byte {
                fields.push((field, *down));
            }
        }
        let instance = self
            .instances
            .get_mut(&actor)
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        for (field, down) in fields {
            instance.insert(field, StoredValue::Value(Value::Byte(u8::from(down))));
        }
        Ok(())
    }

    pub fn set_player_input(&mut self, input: PlayerInput) -> DispatchResult<()> {
        if ![
            input.base_x,
            input.base_y,
            input.strafe,
            input.mouse_x,
            input.mouse_y,
        ]
        .into_iter()
        .all(f32::is_finite)
        {
            return Err(DispatchError::InvalidPlayerInput {
                message: "input axes must be finite".to_owned(),
            });
        }
        let pressed_jump =
            input.jump && !(input.space_pressed && self.player_is_carrying_actor()?);
        let actor = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&actor)
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let result: DispatchResult<()> = (|| {
            for (name, value) in [
                ("aBaseX", Value::Float(input.base_x)),
                ("aBaseY", Value::Float(input.base_y)),
                ("aStrafe", Value::Float(input.strafe)),
                ("aMouseX", Value::Float(input.mouse_x)),
                ("aMouseY", Value::Float(input.mouse_y)),
                ("aBroomYaw", Value::Float(input.mouse_x)),
                ("aBroomPitch", Value::Float(-input.mouse_y)),
                ("bAltFire", Value::Byte(u8::from(input.alt_fire))),
                ("bBroomYawLeft", Value::Byte(u8::from(input.broom_yaw_left))),
                (
                    "bBroomYawRight",
                    Value::Byte(u8::from(input.broom_yaw_right)),
                ),
                ("bBroomPitchUp", Value::Byte(u8::from(input.broom_pitch_up))),
                (
                    "bBroomPitchDown",
                    Value::Byte(u8::from(input.broom_pitch_down)),
                ),
                ("bBroomBoost", Value::Byte(u8::from(input.broom_boost))),
                ("bBroomBrake", Value::Byte(u8::from(input.broom_brake))),
                (
                    "bBroomAction",
                    Value::Byte(u8::from(input.jump || input.broom_action)),
                ),
                ("bPressedJump", Value::Bool(pressed_jump)),
            ] {
                self.set_actor_value(&class, &mut instance, name, value)
                    .map_err(|message| DispatchError::InvalidPlayerInput { message })?;
            }
            if (input.space_pressed || input.space_released)
                && let Some(field) = self.find_property(&class, "bSkipKeyPressed", 0)?
            {
                instance.insert(
                    field,
                    StoredValue::Value(Value::Bool(input.space_pressed && !input.space_released)),
                );
            }
            Ok(())
        })();
        self.instances.insert(actor, instance);
        result?;
        self.player_alt_fire_pressed |= input.alt_fire_pressed;
        if input.space_pressed {
            self.player_space_pressed = true;
        }
        if input.space_released {
            self.player_space_pressed = false;
        }
        // A script console receives the key events and keeps these fields
        // itself (HP2's `HPConsole.KeyEvent`); the host console needs them
        // written for it.
        if self.script_console.is_none() {
            if input.alt_fire_pressed {
                self.set_console_flag("bSpaceReleased", false)?;
            }
            if input.alt_fire_released {
                self.set_console_flag("bSpaceReleased", true)?;
            }
            if input.space_pressed {
                self.set_console_flag("bSpacePressed", true)?;
            }
            if input.space_released {
                self.set_console_flag("bSpacePressed", false)?;
            }
        }
        Ok(())
    }

    pub(super) fn player_is_carrying_actor(&mut self) -> DispatchResult<bool> {
        let actor = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let instance = self
            .instances
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        Ok(matches!(
            self.instance_property(&class, &instance, "CarryingActor")?,
            Some(StoredValue::Object(Some(_)))
        ))
    }

    pub fn dispatch_player_event(
        &mut self,
        event: &str,
        arguments: &[Value],
    ) -> DispatchResult<Vec<ActorAction>> {
        let actor = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        self.dispatch_event_with_arguments(
            actor,
            Path::new(class.package.as_ref()),
            class.export_index,
            event,
            arguments,
        )
    }

    pub fn tick_player(
        &mut self,
        input: PlayerInput,
        delta_time: f32,
    ) -> DispatchResult<Vec<ActorAction>> {
        self.set_player_input(input)?;
        let mut actions = Vec::new();
        self.tick_player_events(delta_time, &mut actions)?;
        Ok(actions)
    }

    pub fn player_view(
        &mut self,
        location: [f32; 3],
        rotation: [i32; 3],
    ) -> DispatchResult<(PlayerView, Vec<ActorAction>)> {
        let actor = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class_id = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class_id)?;
        let handle = self.object_handle(
            self.actor_objects
                .get(&actor)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor })?,
        )?;
        let arguments = [
            Value::Object(handle),
            Value::Vector(location),
            Value::Rotator(rotation),
        ];
        let mut output_arguments = arguments.to_vec();
        let actions =
            if let Some(function) = self.find_actor_function(actor, class, "PlayerCalcView", 0)? {
                let actor_class = self.resolved_object(&class_id)?;
                self.execute_actor_function_with_outputs(
                    actor,
                    &actor_class,
                    &function,
                    &arguments,
                    &mut output_arguments,
                )?
            } else {
                Vec::new()
            };
        let [
            Value::Object(view_handle),
            Value::Vector(location),
            Value::Rotator(rotation),
        ] = output_arguments.as_slice()
        else {
            return Err(DispatchError::InvalidPlayerView {
                message: format!("PlayerCalcView returned {output_arguments:?}"),
            });
        };
        let view_actor = if *view_handle == 0 {
            actor
        } else {
            self.actor_for_handle(*view_handle)?
        };
        let fov_degrees = self
            .actor_float_property(actor, "FovAngle")?
            .unwrap_or(90.0);
        // Retail takes `tan(FovAngle / 2)` unclamped, and HP2's diary cutscenes
        // set 200 degrees (HP2 `Engine.dll` `0x1038ae34`).
        if !(fov_degrees > 0.0 && fov_degrees < 360.0) {
            return Err(DispatchError::InvalidPlayerView {
                message: format!("FovAngle is {fov_degrees}"),
            });
        }
        let flash_fog = self
            .actor_plane_property(actor, "FlashFog")?
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        Ok((
            PlayerView {
                actor: view_actor,
                location: *location,
                rotation: *rotation,
                fov_degrees,
                flash_fog,
            },
            actions,
        ))
    }

    fn actor_plane_property(
        &mut self,
        actor: usize,
        name: &str,
    ) -> DispatchResult<Option<[f32; 4]>> {
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let instance = self
            .instances
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let Some(StoredValue::Value(Value::Struct(fields))) =
            self.instance_property(&class, &instance, name)?
        else {
            return Ok(None);
        };
        let component = |name| match fields.get(name) {
            Some(Value::Float(value)) if value.is_finite() => Some(*value),
            _ => None,
        };
        Ok(component("X")
            .zip(component("Y"))
            .zip(component("Z"))
            .zip(component("W"))
            .map(|(((x, y), z), w)| [x, y, z, w]))
    }

    pub(super) fn actor_float_property(
        &mut self,
        actor: usize,
        name: &str,
    ) -> DispatchResult<Option<f32>> {
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let instance = self
            .instances
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        Ok(match self.instance_property(&class, &instance, name)? {
            Some(StoredValue::Value(Value::Float(value))) => Some(value),
            _ => None,
        })
    }

    /// Services HP2's queued save the way `UGameEngine::Tick` does (HP2
    /// `Engine.dll` `0x103a9bb7`-`0x103a9ce4`). `PlayerPawn.SaveGame` only sets
    /// the viewport pawn's `bQueuedToSaveGame`. The next engine tick clears it,
    /// calls `UGameEngine::SaveGame(0)` and returns before ticking the level.
    /// `SaveGame` (`0x103ab430`) sends `PreSaveGame` to every level actor,
    /// then writes `Save0.usa`, the slot HP2's menus load with `LoadGame 0`.
    /// Returns `None` when no save is queued; HP1's `PlayerPawn` has no flag.
    pub(in crate::world) fn service_queued_save(
        &mut self,
    ) -> DispatchResult<Option<Vec<ActorAction>>> {
        let Some(player) = self.player_actor else {
            return Ok(None);
        };
        let class = self
            .actor_classes
            .get(&player)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: player })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&player)
            .ok_or(DispatchError::ActiveActorContext { actor: player })?;
        let queued: DispatchResult<bool> = (|| {
            if !matches!(
                self.instance_property(&class, &instance, "bQueuedToSaveGame")?,
                Some(StoredValue::Value(Value::Bool(true)))
            ) {
                return Ok(false);
            }
            self.set_actor_value(
                &class,
                &mut instance,
                "bQueuedToSaveGame",
                Value::Bool(false),
            )
            .map_err(|message| DispatchError::UnresolvedObject { message })?;
            Ok(true)
        })();
        self.instances.insert(player, instance);
        if !queued? {
            return Ok(None);
        }
        let mut actions = Vec::new();
        let mut actors = self.actor_classes.keys().copied().collect::<Vec<_>>();
        actors.sort_unstable();
        for actor in actors {
            if self.destroyed.contains(&actor) {
                continue;
            }
            actions.extend(self.dispatch_actor_event(actor, "PreSaveGame", &[])?);
        }
        if let Some(host) = self.console_command_host.as_deref_mut() {
            host.console_command(player, "UGameEngine", "SaveGame 0");
        }
        Ok(Some(actions))
    }

    pub(super) fn clear_player_motion_input(&mut self) -> DispatchResult<()> {
        let actor = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&actor)
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let result = (|| {
            for name in ["aForward", "aTurn", "aLookUp"] {
                self.set_actor_value(&class, &mut instance, name, Value::Float(0.0))
                    .map_err(|message| DispatchError::InvalidPlayerInput { message })?;
            }
            Ok(())
        })();
        self.instances.insert(actor, instance);
        result
    }
}

fn spell_lesson_points(points: Option<&StoredValue>) -> std::result::Result<(i32, i32), String> {
    let Some(StoredValue::Array(points)) = points else {
        return Err(format!("iNumHousePoints is {points:?}"));
    };
    let rounds = points
        .get(..4)
        .ok_or_else(|| format!("iNumHousePoints has only {} entries", points.len()))?;
    let values = rounds
        .iter()
        .map(|point| match point {
            StoredValue::Value(Value::Int(point)) => Ok(*point),
            point => Err(format!("round score is {point:?}")),
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let total = values
        .iter()
        .try_fold(0_i32, |total, point| total.checked_add(*point))
        .ok_or_else(|| "round score total overflows i32".to_owned())?;
    Ok((total - values[3], total))
}

fn cutscene_camera_is_moving(state: Option<&str>, tracking_point: Option<&StoredValue>) -> bool {
    if state.is_some_and(|state| state.eq_ignore_ascii_case("CutState")) {
        return true;
    }
    let Some(StoredValue::Value(Value::Vector(tracking_point))) = tracking_point else {
        return false;
    };
    tracking_point.iter().any(|component| component.abs() > 0.5)
}

fn normalized_health(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spell_lesson_points_award_all_four_authored_rounds() {
        let points = StoredValue::Array(
            [5, 10, 15, 20]
                .map(|point| StoredValue::Value(Value::Int(point)))
                .to_vec(),
        );

        assert_eq!(spell_lesson_points(Some(&points)), Ok((30, 50)));
    }

    #[test]
    fn cutscene_camera_finishes_its_release_and_follow_movement() {
        let moving = StoredValue::Value(Value::Vector([1.0, 0.0, 0.0]));
        let settled = StoredValue::Value(Value::Vector([0.0, 0.0, 0.0]));

        assert!(cutscene_camera_is_moving(Some("CutState"), Some(&settled)));
        assert!(cutscene_camera_is_moving(
            Some("StandardState"),
            Some(&moving)
        ));
        assert!(!cutscene_camera_is_moving(
            Some("StandardState"),
            Some(&settled)
        ));
    }
}
