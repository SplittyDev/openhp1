use super::*;

const GAME_STATE_TOKEN_PREFIX: &str = "GSTATE";

impl ScriptRuntime {
    /// HP2's `ULevel::ScreenActorsByGameState` (`Engine.dll` `0x103b86d0`),
    /// which the map loader (`0x103a764f`) calls for every level package but
    /// `Entry` after `SetInitialState`, the base pass, and `SpawnPlayActor`,
    /// before the first tick.
    ///
    /// The first `bIsPlayer` pawn's upper-cased `CurrentGameState` selects the
    /// state. An empty or `NONE` state, or one missing from the pawn's
    /// `GameStateMasterList`, skips the pass. Each actor's upper-cased `Group`
    /// is scanned for comma-terminated `GSTATE` tokens; a token equal to the
    /// current state sets `bInCurrentGameState` unless `ExcludeGameStates`
    /// names it, an `ExcludeGameStates` containing it clears the flag, and an
    /// actor whose `Group` holds only other tokens is cleared. Actors without
    /// tokens or exclusions keep their flag. Every actor then receives
    /// `OnResolveGameState`. HP1's `PlayerPawn` declares no `CurrentGameState`,
    /// so its levels always take the empty-state exit. The original also reads
    /// a `GAMESTATE=` command-line override, which OpenHP1 does not expose.
    pub fn screen_actors_by_game_state(&mut self) -> DispatchResult<Vec<ActorAction>> {
        let mut actions = Vec::new();
        let level_package = self
            .level_info
            .and_then(|level| self.actor_objects.get(&level))
            .and_then(|object| Path::new(object.package.as_ref()).file_stem())
            .and_then(|stem| stem.to_str());
        if level_package.is_some_and(|name| name.eq_ignore_ascii_case("Entry")) {
            return Ok(actions);
        }
        let mut actors = self.actor_classes.keys().copied().collect::<Vec<_>>();
        actors.sort_unstable();
        actors.retain(|actor| !self.destroyed.contains(actor));
        let Some(screen) = self.game_state_screen(&actors)? else {
            return Ok(actions);
        };
        if !screen.master_list.contains(&screen.current) {
            actions.push(ActorAction::Log {
                actor: screen.player,
                message: "**** Caution: The player pawn has an Invalid CurrentGameState for this package Load.".to_owned(),
                tag: None,
            });
            return Ok(actions);
        }
        for actor in actors {
            self.screen_actor_game_state(actor, &screen, &mut actions)?;
            self.call_other_actor_event(actor, "OnResolveGameState", Vec::new(), &mut actions)
                .map_err(|message| DispatchError::UnresolvedObject { message })?;
        }
        Ok(actions)
    }

    fn game_state_screen(&mut self, actors: &[usize]) -> DispatchResult<Option<GameStateScreen>> {
        for &actor in actors {
            let class = self.actor_class(actor)?;
            if !self.class_has_name(&class, "Pawn")? {
                continue;
            }
            let instance = self
                .instances
                .remove(&actor)
                .ok_or(DispatchError::ActiveActorContext { actor })?;
            let result = (|| {
                if self.optional_actor_bool(&class, &instance, "bIsPlayer")? != Some(true) {
                    return Ok(None);
                }
                let current = self
                    .optional_actor_string(&class, &instance, "CurrentGameState")?
                    .unwrap_or_default()
                    .to_ascii_uppercase();
                if current.is_empty() || current.eq_ignore_ascii_case("NONE") {
                    return Ok(Some(None));
                }
                let master_list = self
                    .optional_actor_string(&class, &instance, "GameStateMasterList")?
                    .unwrap_or_default();
                let token_length = match self
                    .instance_property(&class, &instance, "GameStateTokenLen")
                    .map_err(|error| error.to_string())?
                {
                    Some(StoredValue::Value(Value::Int(length))) => length,
                    value => return Err(format!("GameStateTokenLen is {value:?}")),
                };
                Ok(Some(Some(GameStateScreen {
                    player: actor,
                    current,
                    master_list,
                    token_length,
                })))
            })();
            self.instances.insert(actor, instance);
            match result.map_err(|message| DispatchError::UnresolvedObject { message })? {
                None => continue,
                Some(screen) => return Ok(screen),
            }
        }
        Ok(None)
    }

    fn screen_actor_game_state(
        &mut self,
        actor: usize,
        screen: &GameStateScreen,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<()> {
        let class = self.actor_class(actor)?;
        let mut instance = self
            .instances
            .remove(&actor)
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let result = (|| {
            let group = self
                .optional_actor_name(&class, &instance, "Group")?
                .unwrap_or_default();
            let exclude = self
                .optional_actor_string(&class, &instance, "ExcludeGameStates")?
                .unwrap_or_default();
            let membership = game_state_membership(&group, &exclude, screen, |token| {
                actions.push(ActorAction::Log {
                    actor,
                    message: format!("*** GameState ERROR: invalid GameState Token: {token}!!!"),
                    tag: None,
                });
            });
            if let Some(member) = membership {
                self.set_actor_value(
                    &class,
                    &mut instance,
                    "bInCurrentGameState",
                    Value::Bool(member),
                )?;
            }
            Ok(())
        })();
        self.instances.insert(actor, instance);
        result.map_err(|message: String| DispatchError::UnresolvedObject { message })
    }

    fn actor_class(&mut self, actor: usize) -> DispatchResult<ResolvedObject> {
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        self.resolved_object(&class)
    }

    pub(super) fn optional_actor_string(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &str,
    ) -> std::result::Result<Option<String>, String> {
        match self
            .instance_property(class, instance, name)
            .map_err(|error| error.to_string())?
        {
            Some(StoredValue::Value(Value::String(value))) => Ok(Some(value)),
            Some(value) => Err(format!("actor property {name} is {value:?}")),
            None => Ok(None),
        }
    }
}

struct GameStateScreen {
    player: usize,
    current: String,
    master_list: String,
    token_length: i32,
}

/// The per-actor loop of `ScreenActorsByGameState` (`0x103b8a49`..`0x103b8d7f`):
/// `Some` is the new `bInCurrentGameState`, `None` leaves it unchanged.
fn game_state_membership(
    group: &str,
    exclude: &str,
    screen: &GameStateScreen,
    mut invalid_token: impl FnMut(&str),
) -> Option<bool> {
    let mut tokens = group.to_ascii_uppercase();
    let mut saw_token = false;
    loop {
        if !exclude.is_empty() && exclude.to_ascii_uppercase().contains(&screen.current) {
            return Some(false);
        }
        let Some(start) = tokens.find(GAME_STATE_TOKEN_PREFIX) else {
            return saw_token.then_some(false);
        };
        saw_token = true;
        tokens = tokens[start..].to_owned();
        let end = tokens.find(',').unwrap_or(tokens.len());
        let token = tokens[..end].to_owned();
        if i32::try_from(token.chars().count()).ok() == Some(screen.token_length)
            && screen.master_list.contains(&token)
        {
            if token == screen.current && !exclude.contains(&screen.current) {
                return Some(true);
            }
        } else {
            invalid_token(&token);
        }
        tokens = tokens[token.len()..].to_owned();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(current: &str) -> GameStateScreen {
        GameStateScreen {
            player: 0,
            current: current.to_owned(),
            master_list: "GSTATE000,GSTATE010,GSTATE020".to_owned(),
            token_length: 9,
        }
    }

    fn membership(group: &str, exclude: &str, current: &str) -> (Option<bool>, Vec<String>) {
        let mut invalid = Vec::new();
        let member = game_state_membership(group, exclude, &screen(current), |token| {
            invalid.push(token.to_owned())
        });
        (member, invalid)
    }

    #[test]
    fn screens_group_tokens_against_the_current_game_state() {
        assert_eq!(
            membership("GState010", "", "GSTATE000"),
            (Some(false), vec![])
        );
        assert_eq!(
            membership("GState010", "", "GSTATE010"),
            (Some(true), vec![])
        );
        assert_eq!(
            membership("Lights,GSTATE000,gstate020", "", "GSTATE020"),
            (Some(true), vec![])
        );
        assert_eq!(membership("Lights", "", "GSTATE000"), (None, vec![]));
        assert_eq!(membership("None", "", "GSTATE000"), (None, vec![]));
    }

    #[test]
    fn exclusions_clear_membership_even_without_group_tokens() {
        assert_eq!(
            membership("", "gstate000", "GSTATE000"),
            (Some(false), vec![])
        );
        assert_eq!(
            membership("GSTATE000", "GSTATE000", "GSTATE000"),
            (Some(false), vec![])
        );
        assert_eq!(membership("", "GSTATE010", "GSTATE000"), (None, vec![]));
    }

    #[test]
    fn reports_tokens_with_the_wrong_length_or_outside_the_master_list() {
        assert_eq!(
            membership("GSTATE0,GSTATE999,GSTATE000", "", "GSTATE000"),
            (
                Some(true),
                vec!["GSTATE0".to_owned(), "GSTATE999".to_owned()]
            )
        );
    }
}
