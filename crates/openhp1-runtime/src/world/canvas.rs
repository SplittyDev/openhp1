//! The viewport `Canvas` and the overlay pass that hands it to script.

use super::*;

/// One textured rectangle a Canvas native drew, in canvas pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasTile {
    pub texture: RuntimeObject,
    pub x: f32,
    pub y: f32,
    pub xl: f32,
    pub yl: f32,
    pub u: f32,
    pub v: f32,
    pub ul: f32,
    pub vl: f32,
    /// `DrawColor`'s red, green, and blue, which modulate the texture.
    pub color: [u8; 3],
    /// The `EPolyFlags` the render device receives (see [`CanvasTile::MASKED`]).
    pub poly_flags: u32,
    pub z: f32,
}

/// One `Canvas.DrawActor` call. HP2 `Engine.dll`'s `UCanvas::execDrawActor`
/// (`0x10391c00`) draws the actor with the viewport's scene renderer, in the
/// viewport's view, into the frame the tiles also draw on.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasActorDraw {
    pub actor: usize,
    /// How many of the pass's tiles were drawn before this actor.
    pub after_tiles: usize,
    /// `ClearZ`: the depth buffer is cleared before the actor is drawn, so
    /// it covers everything drawn so far; otherwise it is depth tested
    /// against the scene.
    pub clear_z: bool,
    /// `WireFrame`: the viewport's `RendMap` is `REN_Wire` for the draw.
    pub wireframe: bool,
}

/// What one overlay pass drew, in drawing order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CanvasFrame {
    pub tiles: Vec<CanvasTile>,
    pub actors: Vec<CanvasActorDraw>,
}

impl CanvasTile {
    pub const INVISIBLE: u32 = 0x0000_0001;
    pub const MASKED: u32 = 0x0000_0002;
    pub const TRANSLUCENT: u32 = 0x0000_0004;
    pub const MODULATED: u32 = 0x0000_0040;
    pub const NO_SMOOTH: u32 = 0x0000_0800;
}

const PF_TWO_SIDED: u32 = 0x0000_0100;
/// `WrappedPrint` ORs this with `PF_Masked | PF_NoSmooth` for every glyph
/// (HP2 `Engine.dll` `0x1038ff62`); its meaning is not established.
const PF_TEXT_UNKNOWN: u32 = 0x0100_0000;
const STY_NONE: u8 = 0;
const STY_TRANSLUCENT: u8 = 3;
const STY_MODULATED: u8 = 4;

const CANVAS_STR_LEN: u16 = 464;
const CANVAS_DRAW_TEXT: u16 = 465;
const CANVAS_DRAW_TILE: u16 = 466;
const CANVAS_DRAW_ACTOR: u16 = 467;
const CANVAS_DRAW_TILE_CLIPPED: u16 = 468;
const CANVAS_DRAW_TEXT_CLIPPED: u16 = 469;
const CANVAS_TEXT_SIZE: u16 = 470;
const CANVAS_DRAW_CLIPPED_ACTOR: u16 = 471;
const CANVAS_DRAW_PORTAL: u16 = 480;

pub(super) const fn is_canvas_draw_actor(index: u16) -> bool {
    index == CANVAS_DRAW_ACTOR
}

pub(super) fn is_canvas_native(index: u16) -> bool {
    matches!(
        index,
        CANVAS_STR_LEN
            | CANVAS_DRAW_TEXT
            | CANVAS_DRAW_TILE
            | CANVAS_DRAW_ACTOR
            | CANVAS_DRAW_TILE_CLIPPED
            | CANVAS_DRAW_TEXT_CLIPPED
            | CANVAS_TEXT_SIZE
            | CANVAS_DRAW_CLIPPED_ACTOR
            | CANVAS_DRAW_PORTAL
    )
}

impl ScriptRuntime {
    /// Runs one overlay pass on a `width` x `height` viewport and returns the
    /// tiles script drew. The engine prepares the Canvas for the frame and
    /// calls the viewport actor's `PostRender(Canvas)`; `PlayerPawn.PostRender`
    /// spawns `myHUD` from `HUDType` when needed and forwards to
    /// `myHUD.PostRender(Canvas)`.
    pub fn render_canvas(
        &mut self,
        width: u32,
        height: u32,
    ) -> DispatchResult<(CanvasFrame, Vec<ActorAction>)> {
        let Some(player) = self.player_actor else {
            return Ok((CanvasFrame::default(), Vec::new()));
        };
        let canvas_class = self
            .packages
            .find_object("Engine.Canvas", "Class")?
            .ok_or_else(|| DispatchError::UnresolvedObject {
                message: "Engine.Canvas class is missing".to_owned(),
            })?;
        let mut instance = match self.host_canvas.take() {
            Some((_, instance)) => instance,
            None => self.load_class_defaults(&canvas_class, 0)?,
        };
        let width = width.max(1);
        let height = height.max(1);
        for (name, value) in [
            ("ClipX", Value::Float(width as f32)),
            ("ClipY", Value::Float(height as f32)),
            (
                "SizeX",
                Value::Int(i32::try_from(width).unwrap_or(i32::MAX)),
            ),
            (
                "SizeY",
                Value::Int(i32::try_from(height).unwrap_or(i32::MAX)),
            ),
        ] {
            self.set_actor_stored(
                &canvas_class,
                &mut instance,
                name,
                StoredValue::Value(value),
            )
            .map_err(|message| DispatchError::UnresolvedObject { message })?;
        }
        self.host_canvas = Some((
            object_id(&canvas_class.package, canvas_class.export_index),
            instance,
        ));
        self.canvas_output = CanvasOutput {
            frame: [width as f32, height as f32],
            tiles: Vec::new(),
            actors: Vec::new(),
        };
        let canvas = Value::Object(self.object_handle(host_canvas_id())?);
        let mut actions = Vec::new();
        if let Some(reset) = self.find_function(
            ResolvedObject {
                package: Arc::clone(&canvas_class.package),
                export_index: canvas_class.export_index,
            },
            "Reset",
            0,
        )? {
            let (class_id, mut instance) = self
                .host_canvas
                .take()
                .expect("the Canvas was stored above");
            let result = self.execute_function(
                player,
                &canvas_class,
                &reset,
                &[],
                &mut instance,
                &mut actions,
                0,
            );
            self.host_canvas = Some((class_id, instance));
            result?;
        }
        let class = self
            .actor_classes
            .get(&player)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: player })?;
        actions.extend(self.dispatch_event_with_arguments(
            player,
            Path::new(class.package.as_ref()),
            class.export_index,
            "PostRender",
            std::slice::from_ref(&canvas),
        )?);
        self.render_script_console(&canvas, width, height, &mut actions)?;
        Ok((
            CanvasFrame {
                tiles: std::mem::take(&mut self.canvas_output.tiles),
                actors: std::mem::take(&mut self.canvas_output.actors),
            },
            actions,
        ))
    }

    /// `UCanvas::execDrawActor` (HP2 `Engine.dll` `0x10391c00`) for a call
    /// made by `current_actor`. The native switches the viewport to wireframe
    /// for `WireFrame`, clears `A.bHidden`, clears the depth buffer for
    /// `ClearZ`, has the scene renderer draw `A`, then sets `A.bHidden` and
    /// restores the render mode. It reads no Canvas state and leaves `A`
    /// hidden whatever it was before.
    pub(super) fn canvas_draw_actor(
        &mut self,
        current_actor: usize,
        current_class: &ResolvedObject,
        arguments: &[Value],
        current_instance: &mut InstanceState,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<()> {
        // The native dereferences `A` without a check; script passes a
        // live actor.
        let Some(Value::Object(handle)) = arguments.first() else {
            return Ok(());
        };
        if *handle <= 0 {
            return Ok(());
        }
        let actor = self.actor_for_handle(*handle)?;
        let wireframe = matches!(arguments.get(1), Some(Value::Bool(true)));
        let clear_z = matches!(arguments.get(2), Some(Value::Bool(true)));
        self.canvas_output.actors.push(CanvasActorDraw {
            actor,
            after_tiles: self.canvas_output.tiles.len(),
            clear_z,
            wireframe,
        });
        let hidden_error = |message| DispatchError::UnresolvedObject { message };
        let was_hidden = if actor == current_actor {
            let hidden = self
                .actor_bool(current_class, current_instance, "bHidden")
                .map_err(hidden_error)?;
            self.set_actor_value(
                current_class,
                current_instance,
                "bHidden",
                Value::Bool(true),
            )
            .map_err(hidden_error)?;
            hidden
        } else {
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
            let result = self
                .actor_bool(&class, &instance, "bHidden")
                .and_then(|hidden| {
                    self.set_actor_value(&class, &mut instance, "bHidden", Value::Bool(true))
                        .map(|()| hidden)
                });
            self.instances.insert(actor, instance);
            result.map_err(hidden_error)?
        };
        if !was_hidden {
            actions.push(ActorAction::SetHidden {
                actor,
                hidden: true,
            });
        }
        Ok(())
    }

    /// Runs a Canvas native and returns its value and its `out` arguments by
    /// parameter index. `class` and `instance` are the Canvas's.
    pub(super) fn canvas_native(
        &mut self,
        index: u16,
        class: &ResolvedObject,
        arguments: &[Value],
        instance: &mut InstanceState,
    ) -> DispatchResult<(Value, Vec<(usize, Value)>)> {
        let mut canvas = self.read_canvas_state(class, instance)?;
        let outputs = match index {
            CANVAS_DRAW_TILE => {
                self.canvas_draw_tile(&mut canvas, arguments)?;
                Vec::new()
            }
            CANVAS_DRAW_TILE_CLIPPED => {
                self.canvas_draw_tile_clipped(&mut canvas, arguments)?;
                Vec::new()
            }
            CANVAS_DRAW_TEXT => {
                self.canvas_draw_text(&mut canvas, arguments)?;
                Vec::new()
            }
            CANVAS_DRAW_TEXT_CLIPPED => {
                self.canvas_draw_text_clipped(&mut canvas, arguments)?;
                Vec::new()
            }
            CANVAS_STR_LEN | CANVAS_TEXT_SIZE => {
                self.canvas_measure(&mut canvas, arguments, index == CANVAS_TEXT_SIZE)?
            }
            _ => {
                return Err(DispatchError::UnresolvedObject {
                    message: format!(
                        "Canvas native {index} (DrawClippedActor or DrawPortal) is not implemented"
                    ),
                });
            }
        };
        self.write_canvas_state(class, instance, &canvas)?;
        Ok((Value::None, outputs))
    }

    fn read_canvas_state(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
    ) -> DispatchResult<CanvasState> {
        let float = |runtime: &mut Self, name| -> DispatchResult<f32> {
            Ok(match runtime.instance_property(class, instance, name)? {
                Some(StoredValue::Value(Value::Float(value))) if value.is_finite() => value,
                _ => 0.0,
            })
        };
        let space = [float(self, "SpaceX")?, float(self, "SpaceY")?];
        let org = [float(self, "OrgX")?, float(self, "OrgY")?];
        let clip = [float(self, "ClipX")?, float(self, "ClipY")?];
        let cur = [float(self, "CurX")?, float(self, "CurY")?];
        let z = float(self, "Z")?;
        let cur_yl = float(self, "CurYL")?;
        let style = match self.instance_property(class, instance, "Style")? {
            Some(StoredValue::Value(Value::Byte(style))) => style,
            _ => 0,
        };
        let boolean = |runtime: &mut Self, name| -> DispatchResult<bool> {
            Ok(matches!(
                runtime.instance_property(class, instance, name)?,
                Some(StoredValue::Value(Value::Bool(true)))
            ))
        };
        let center = boolean(self, "bCenter")?;
        let no_smooth = boolean(self, "bNoSmooth")?;
        let object = |runtime: &mut Self, name| -> DispatchResult<Option<ObjectId>> {
            Ok(match runtime.instance_property(class, instance, name)? {
                Some(StoredValue::Object(object)) => object,
                _ => None,
            })
        };
        let font = object(self, "Font")?;
        let med_font = object(self, "MedFont")?;
        let big_fonts = [object(self, "BigFont")?, object(self, "LargeFont")?];
        let color = match self.instance_property(class, instance, "DrawColor")? {
            Some(StoredValue::Value(Value::Struct(fields))) => {
                let byte = |name: &str| {
                    fields
                        .iter()
                        .find(|(field, _)| field.eq_ignore_ascii_case(name))
                        .and_then(|(_, value)| match value {
                            Value::Byte(value) => Some(*value),
                            _ => None,
                        })
                        .unwrap_or(0)
                };
                [byte("R"), byte("G"), byte("B")]
            }
            _ => [0; 3],
        };
        Ok(CanvasState {
            font,
            med_font,
            big_fonts,
            space,
            org,
            clip,
            cur,
            z,
            style,
            cur_yl,
            color,
            center,
            no_smooth,
        })
    }

    /// Writes back the fields Canvas natives change.
    fn write_canvas_state(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        canvas: &CanvasState,
    ) -> DispatchResult<()> {
        for (name, value) in [
            ("ClipX", canvas.clip[0]),
            ("CurX", canvas.cur[0]),
            ("CurY", canvas.cur[1]),
            ("CurYL", canvas.cur_yl),
        ] {
            self.set_actor_stored(
                class,
                instance,
                name,
                StoredValue::Value(Value::Float(value)),
            )
            .map_err(|message| DispatchError::UnresolvedObject { message })?;
        }
        Ok(())
    }

    /// `execDrawTile` (HP2 `Engine.dll` `0x103918b0`): draws at
    /// `Org + Cur` unless `Style` is none, then always advances
    /// `CurX += XL + SpaceX` and raises `CurYL` to `YL`.
    fn canvas_draw_tile(
        &mut self,
        canvas: &mut CanvasState,
        arguments: &[Value],
    ) -> DispatchResult<()> {
        let Some(texture) = self.canvas_texture_argument(arguments.first())? else {
            return Ok(());
        };
        let [xl, yl, u, v, ul, vl] =
            std::array::from_fn(|index| float_argument(arguments, index + 1));
        if canvas.style != STY_NONE {
            let flags = self.canvas_tile_flags(canvas, &texture)?;
            self.canvas_output.push_tile(
                texture,
                [
                    canvas.org[0] + canvas.cur[0],
                    canvas.org[1] + canvas.cur[1],
                    xl,
                    yl,
                ],
                [u, v, ul, vl],
                canvas.color,
                flags,
                canvas.z,
            );
        }
        canvas.cur[0] += xl + canvas.space[0];
        canvas.cur_yl = canvas.cur_yl.max(yl);
        Ok(())
    }

    /// `execDrawTileClipped` (`0x103921d0`): crops the tile to
    /// `[0, Clip]` in cursor space, scaling its UVs, moves a negative cursor to
    /// zero, draws, and advances by the cropped size.
    fn canvas_draw_tile_clipped(
        &mut self,
        canvas: &mut CanvasState,
        arguments: &[Value],
    ) -> DispatchResult<()> {
        let Some(texture) = self.canvas_texture_argument(arguments.first())? else {
            return Ok(());
        };
        let [mut xl, mut yl, mut u, mut v, mut ul, mut vl] =
            std::array::from_fn(|index| float_argument(arguments, index + 1));
        if xl <= 0.0 || yl <= 0.0 {
            return Ok(());
        }
        if canvas.cur[0] < 0.0 {
            let delta = ul * canvas.cur[0] / xl;
            u -= delta;
            ul += delta;
            xl += canvas.cur[0];
            canvas.cur[0] = 0.0;
        }
        if canvas.cur[1] < 0.0 {
            let delta = vl * canvas.cur[1] / yl;
            v -= delta;
            vl += delta;
            yl += canvas.cur[1];
            canvas.cur[1] = 0.0;
        }
        if xl > canvas.clip[0] - canvas.cur[0] {
            ul += (canvas.clip[0] - canvas.cur[0] - xl) * ul / xl;
            xl = canvas.clip[0] - canvas.cur[0];
        }
        if yl > canvas.clip[1] - canvas.cur[1] {
            vl += (canvas.clip[1] - canvas.cur[1] - yl) * vl / yl;
            yl = canvas.clip[1] - canvas.cur[1];
        }
        if canvas.style != STY_NONE {
            let flags = self.canvas_tile_flags(canvas, &texture)?;
            self.canvas_output.push_tile(
                texture,
                [
                    canvas.org[0] + canvas.cur[0],
                    canvas.org[1] + canvas.cur[1],
                    xl,
                    yl,
                ],
                [u, v, ul, vl],
                canvas.color,
                flags,
                canvas.z,
            );
        }
        canvas.cur[0] += canvas.space[0] + xl;
        canvas.cur_yl = canvas.cur_yl.max(yl);
        Ok(())
    }

    /// `execDrawText` (`0x10391590`): `WrappedPrint` unless `Style` is none,
    /// then `CurX += XL`, `CurYL = max(CurYL, YL)`, and with `CR` (default
    /// true) `CurY += CurYL; CurX = 0; CurYL = 0`. `WrappedPrint` has already
    /// moved `CurY` down by each line it printed.
    fn canvas_draw_text(
        &mut self,
        canvas: &mut CanvasState,
        arguments: &[Value],
    ) -> DispatchResult<()> {
        let Some(font) = self.canvas_state_font(canvas)? else {
            return Ok(());
        };
        let text = string_argument(arguments.first());
        let carriage_return = !matches!(arguments.get(1), Some(Value::Bool(false)));
        let char_limit = match arguments.get(2) {
            Some(Value::Int(count)) => usize::try_from(*count).unwrap_or(0),
            _ => 0,
        };
        let (xl, yl) = if canvas.style == STY_NONE {
            (0, 0)
        } else {
            self.canvas_output.wrapped_print(
                canvas,
                &font,
                canvas.style,
                canvas.center,
                &text,
                char_limit,
            )
        };
        canvas.cur[0] += xl as f32;
        canvas.cur_yl = canvas.cur_yl.max(yl as f32);
        if carriage_return {
            canvas.cur[1] += canvas.cur_yl;
            canvas.cur[0] = 0.0;
            canvas.cur_yl = 0.0;
        }
        Ok(())
    }

    /// `execDrawTextClipped` (`0x10392630`): one unwrapped line at the
    /// truncated cursor, each glyph cropped texel for texel to `[0, Clip]`.
    /// With `bCheckHotKey`, `&X` underlines `X` and `&&` prints `&`. The
    /// cursor does not move.
    fn canvas_draw_text_clipped(
        &mut self,
        canvas: &mut CanvasState,
        arguments: &[Value],
    ) -> DispatchResult<()> {
        let Some(font) = self.canvas_state_font(canvas)? else {
            return Ok(());
        };
        if canvas.style == STY_NONE {
            return Ok(());
        }
        let text = string_argument(arguments.first())
            .chars()
            .collect::<Vec<_>>();
        let hot_keys = matches!(arguments.get(1), Some(Value::Bool(true)));
        let flags = text_flags(canvas.style);
        let mut x = canvas.cur[0].trunc();
        let y = canvas.cur[1].trunc();
        let mut index = 0;
        while index < text.len() {
            let mut character = text[index];
            let mut underline = false;
            if hot_keys && character == '&' && index + 1 < text.len() {
                index += 1;
                character = text[index];
                underline = character != '&';
            }
            let Some(glyph) = font.glyph(u32::from(character)) else {
                index += 1;
                continue;
            };
            if underline && let Some(bar) = font.glyph(u32::from('_')) {
                let width = glyph.width.min(bar.width);
                self.canvas_output.push_clipped_glyph(
                    canvas,
                    &GlyphTile { width, ..bar },
                    [x, y],
                    flags,
                );
            }
            self.canvas_output
                .push_clipped_glyph(canvas, &glyph, [x, y], flags);
            x += (glyph.width as f32 + canvas.space[0]).trunc();
            index += 1;
        }
        Ok(())
    }

    /// `execStrLen` (`0x10391260`) and `execTextSize` (`0x103929b0`): measure
    /// with `WrappedPrint` without drawing, from a cursor moved to zero
    /// (`0x1039136b`, `0x10392b11`). `StrLen` wraps at `ClipX`; `TextSize`
    /// measures one unbounded line. Both then restore the cursor (and
    /// `TextSize` `ClipX`) truncated to whole pixels.
    fn canvas_measure(
        &mut self,
        canvas: &mut CanvasState,
        arguments: &[Value],
        text_size: bool,
    ) -> DispatchResult<Vec<(usize, Value)>> {
        let Some(font) = self.canvas_state_font(canvas)? else {
            return Ok(Vec::new());
        };
        let text = string_argument(arguments.first());
        let saved_cur = canvas.cur.map(f32::trunc);
        let saved_clip = canvas.clip[0].trunc();
        canvas.cur = [0.0; 2];
        if text_size {
            canvas.clip[0] = 32767.0;
        }
        let (xl, yl) = self
            .canvas_output
            .wrapped_print(canvas, &font, STY_NONE, false, &text, 0);
        canvas.cur = saved_cur;
        if text_size {
            canvas.clip[0] = saved_clip;
        }
        Ok(vec![
            (1, Value::Float(xl as f32)),
            (2, Value::Float(yl as f32)),
        ])
    }

    /// Tile flags (`0x10391a02`, `0x10391a1a`, `0x1038f9ff`): the style's
    /// blend, two-sided, `bNoSmooth`, and the texture's own `PF_Masked`.
    /// `STY_Masked` itself adds nothing.
    fn canvas_tile_flags(
        &mut self,
        canvas: &CanvasState,
        texture: &RuntimeObject,
    ) -> DispatchResult<u32> {
        let id = ObjectId {
            package: Arc::clone(&texture.package),
            export_index: texture.export_index,
        };
        let texture_flags = match self.canvas_texture_flags.get(&id) {
            Some(flags) => *flags,
            None => {
                let resolved = self.resolved_object(&id)?;
                let flags =
                    openhp1_texture::texture_poly_flags(&resolved.package, resolved.export_index)
                        .map_err(|error| DispatchError::UnresolvedObject {
                        message: format!("Canvas texture flags could not be read: {error}"),
                    })?;
                self.canvas_texture_flags.insert(id, flags);
                flags
            }
        };
        Ok(style_flags(canvas.style)
            | PF_TWO_SIDED
            | if canvas.no_smooth {
                CanvasTile::NO_SMOOTH
            } else {
                0
            }
            | (texture_flags & CanvasTile::MASKED))
    }

    fn canvas_texture_argument(
        &mut self,
        argument: Option<&Value>,
    ) -> DispatchResult<Option<RuntimeObject>> {
        let Some(Value::Object(handle)) = argument else {
            return Ok(None);
        };
        if *handle <= 0 {
            return Ok(None);
        }
        let object = self.object_for_handle(*handle)?;
        Ok(Some(RuntimeObject {
            package: object.package,
            export_index: object.export_index,
        }))
    }

    /// The font text natives print with. HP2 prints `BigFont` and
    /// `LargeFont` text with `MedFont` unless the language is `INT`
    /// (`WrappedPrint`, `0x1038fe99`).
    fn canvas_state_font(
        &mut self,
        canvas: &CanvasState,
    ) -> DispatchResult<Option<Arc<CanvasFont>>> {
        let Some(mut font) = canvas.font.clone() else {
            return Ok(None);
        };
        if canvas.big_fonts.iter().flatten().any(|big| big == &font) {
            let language = self
                .packages
                .config_value("Engine.Engine", "Language")
                .unwrap_or_else(|| "int".to_owned());
            if !language.eq_ignore_ascii_case("INT")
                && let Some(med_font) = canvas.med_font.clone()
            {
                font = med_font;
            }
        }
        self.canvas_font(&font)
    }

    /// The decoded font an object handle names, or `None` for no font.
    pub(super) fn canvas_font(
        &mut self,
        font: &ObjectId,
    ) -> DispatchResult<Option<Arc<CanvasFont>>> {
        if let Some(font) = self.canvas_fonts.get(font) {
            return Ok(font.clone());
        }
        let resolved = self.resolved_object(font)?;
        let decoded = openhp1_texture::Font::decode(&resolved.package, resolved.export_index)
            .map_err(|error| DispatchError::UnresolvedObject {
                message: format!("Canvas font could not be decoded: {error}"),
            })?;
        let mut pages = Vec::with_capacity(decoded.pages.len());
        for page in &decoded.pages {
            let texture = self
                .packages
                .resolve(&resolved.package, page.texture)?
                .map(|texture| RuntimeObject {
                    package: Arc::clone(&texture.package.summary().source),
                    export_index: texture.export_index,
                });
            pages.push(texture);
        }
        let font_value = Some(Arc::new(CanvasFont {
            font: decoded,
            pages,
        }));
        self.canvas_fonts.insert(font.clone(), font_value.clone());
        Ok(font_value)
    }
}

/// What one overlay pass drew, and the frame `DrawTile` crops to.
#[derive(Default)]
pub(super) struct CanvasOutput {
    frame: [f32; 2],
    tiles: Vec<CanvasTile>,
    pub(super) actors: Vec<CanvasActorDraw>,
}

impl CanvasOutput {
    /// `UCanvas::WrappedPrint` (`0x1038fe30`). Breaks `text` into lines that
    /// fit `ClipX` from the cursor, at the last word boundary or, for a first
    /// word that does not fit, mid-word. Draws each line unless `style` is
    /// none, moves `CurY` down by each line height, and returns the widest
    /// line's end and the total height. Text after a line break is dropped.
    fn wrapped_print(
        &mut self,
        canvas: &mut CanvasState,
        font: &CanvasFont,
        style: u8,
        center: bool,
        text: &str,
        char_limit: usize,
    ) -> (i32, i32) {
        let mut xl = 0;
        let mut yl = 0;
        if canvas.clip[0] < 0.0 || canvas.clip[1] < 0.0 || text.is_empty() {
            return (xl, yl);
        }
        let text = text.chars().collect::<Vec<_>>();
        let mut remaining = char_limit;
        let mut start = 0;
        let space_y = canvas.space[1].trunc() as i32;
        loop {
            let line_start = if center {
                0
            } else {
                canvas.cur[0].trunc() as i32
            };
            let mut line_x = line_start;
            let mut line_height = 0;
            let (mut break_width, mut break_count, mut break_height) = (line_start, 0, 0);
            let mut reached_boundary = false;
            let mut index = start;
            while index < text.len() && text[index] != '\n' {
                let (width, height) = font
                    .glyph(u32::from(text[index]))
                    .map_or((0, 0), |glyph| (glyph.width, glyph.height));
                let next_x = line_x + (width as f32 + canvas.space[0]).trunc() as i32;
                if next_x as f32 > canvas.clip[0] {
                    break;
                }
                line_x = next_x;
                line_height = line_height.max(space_y + height);
                let at_boundary = matches!(text.get(index + 1), None | Some(' ' | '\n'));
                reached_boundary |= at_boundary;
                if !reached_boundary || at_boundary {
                    (break_width, break_count, break_height) =
                        (line_x, index + 1 - start, line_height);
                }
                index += 1;
            }
            let mut count = break_count;
            if count == 0 {
                return (xl, yl);
            }
            if char_limit != 0 {
                count = count.min(remaining);
            }
            let top = canvas.org[1] + canvas.cur[1];
            if style != STY_NONE && top < self.frame[1] && top + break_height as f32 > 0.0 {
                let draw_x = if center {
                    (canvas.cur[0] - (break_width / 2) as f32).trunc()
                } else {
                    canvas.cur[0].trunc()
                };
                let flags = text_flags(style);
                let mut x = draw_x;
                for &character in &text[start..start + count] {
                    let Some(glyph) = font.glyph(u32::from(character)) else {
                        continue;
                    };
                    if let Some(texture) = glyph.texture.clone() {
                        self.push_tile(
                            texture,
                            [
                                (canvas.org[0] + x).trunc(),
                                (canvas.org[1] + canvas.cur[1].trunc()).trunc(),
                                glyph.width as f32,
                                glyph.height as f32,
                            ],
                            glyph.uv(),
                            canvas.color,
                            flags,
                            canvas.z,
                        );
                    }
                    x += (glyph.width as f32 + canvas.space[0]).trunc();
                }
            }
            canvas.cur[1] += break_height as f32;
            yl += break_height;
            xl = xl.max(break_width);
            start += count;
            if char_limit != 0 {
                remaining -= count;
                if remaining == 0 {
                    return (xl, yl);
                }
            }
            while text.get(start) == Some(&' ') {
                start += 1;
            }
            if start >= text.len() {
                return (xl, yl);
            }
        }
    }

    /// Crops a `DrawTextClipped` glyph to `[0, Clip]` in cursor space.
    fn push_clipped_glyph(
        &mut self,
        canvas: &CanvasState,
        glyph: &GlyphTile,
        [mut x, mut y]: [f32; 2],
        flags: u32,
    ) {
        let Some(texture) = glyph.texture.clone() else {
            return;
        };
        let [mut u, mut v, _, _] = glyph.uv();
        let mut width = glyph.width as f32;
        let mut height = glyph.height as f32;
        if x + width <= 0.0 || x >= canvas.clip[0] || y + height <= 0.0 || y >= canvas.clip[1] {
            return;
        }
        if x < 0.0 {
            u -= x;
            width += x;
            x = 0.0;
        }
        if y < 0.0 {
            v -= y;
            height += y;
            y = 0.0;
        }
        if x + width > canvas.clip[0] {
            width = (canvas.clip[0] - x).trunc();
        }
        if y + height > canvas.clip[1] {
            height = (canvas.clip[1] - y).trunc();
        }
        self.push_tile(
            texture,
            [canvas.org[0] + x, canvas.org[1] + y, width, height],
            [u, v, width, height],
            canvas.color,
            flags,
            canvas.z,
        );
    }

    /// `UCanvas::DrawTile` (`0x1038f810`): rejects empty and off-frame tiles
    /// and crops the rest to the frame, scaling their UVs.
    fn push_tile(
        &mut self,
        texture: RuntimeObject,
        [mut x, mut y, mut xl, mut yl]: [f32; 4],
        [mut u, mut v, mut ul, mut vl]: [f32; 4],
        color: [u8; 3],
        poly_flags: u32,
        z: f32,
    ) {
        let [frame_x, frame_y] = self.frame;
        if xl <= 0.0 || yl <= 0.0 || x + xl <= 0.0 || y + yl <= 0.0 || x >= frame_x || y >= frame_y
        {
            return;
        }
        if x < 0.0 {
            let delta = x * ul / xl;
            u -= delta;
            ul += delta;
            xl += x;
            x = 0.0;
        }
        if y < 0.0 {
            let delta = y * vl / yl;
            v -= delta;
            vl += delta;
            yl += y;
            y = 0.0;
        }
        if x + xl > frame_x {
            ul += (frame_x - x - xl) * ul / xl;
            xl = frame_x - x;
        }
        if y + yl > frame_y {
            vl += (frame_y - y - yl) * vl / yl;
            yl = frame_y - y;
        }
        self.tiles.push(CanvasTile {
            texture,
            x,
            y,
            xl,
            yl,
            u,
            v,
            ul,
            vl,
            color,
            poly_flags,
            z,
        });
    }
}

/// A `Font` with each page's texture resolved to a runtime object.
pub(super) struct CanvasFont {
    pub(super) font: openhp1_texture::Font,
    pub(super) pages: Vec<Option<RuntimeObject>>,
}

impl CanvasFont {
    /// The page texture and glyph the `ScriptedTexture` text natives use
    /// (`0x10427a90`, `0x10427fb0`): page `code / CharactersPerPage`, glyph
    /// `code % CharactersPerPage`, without the Canvas's lowercase fallback.
    pub(super) fn scripted_glyph(
        &self,
        code: u32,
    ) -> Option<(Option<RuntimeObject>, openhp1_texture::FontCharacter)> {
        let per_page = self.font.characters_per_page.max(1);
        let page = usize::try_from(code / per_page).ok()?;
        let (_, character) = self.font.character(code)?;
        Some((self.pages.get(page).cloned().flatten(), character))
    }

    /// The glyph for a character code (`0x1039000f`): page
    /// `code / CharactersPerPage`, glyph `code % CharactersPerPage`. A
    /// zero-width lowercase letter falls back to its uppercase glyph.
    fn glyph(&self, code: u32) -> Option<GlyphTile> {
        let lookup = |code: u32| {
            let per_page = self.font.characters_per_page.max(1);
            let page = usize::try_from(code / per_page).ok()?;
            let (_, character) = self.font.character(code)?;
            Some(GlyphTile {
                texture: self.pages.get(page).cloned().flatten(),
                start_u: character.start_u,
                start_v: character.start_v,
                width: character.u_size,
                height: character.v_size,
            })
        };
        let glyph = lookup(code);
        if glyph.as_ref().is_none_or(|glyph| glyph.width == 0)
            && (u32::from('a')..=u32::from('z')).contains(&code)
        {
            return lookup(code - 0x20).or(glyph);
        }
        glyph
    }
}

#[derive(Clone)]
struct GlyphTile {
    texture: Option<RuntimeObject>,
    start_u: i32,
    start_v: i32,
    width: i32,
    height: i32,
}

impl GlyphTile {
    /// Glyphs sample one texel above their rectangle:
    /// `V = Clamp(StartV - 1, 0, 9999)` (`0x10390b28`).
    fn uv(&self) -> [f32; 4] {
        [
            self.start_u as f32,
            (self.start_v - 1).clamp(0, 9999) as f32,
            self.width as f32,
            self.height as f32,
        ]
    }
}

/// The Canvas fields natives read and write.
struct CanvasState {
    font: Option<ObjectId>,
    med_font: Option<ObjectId>,
    /// `BigFont` and `LargeFont`.
    big_fonts: [Option<ObjectId>; 2],
    space: [f32; 2],
    org: [f32; 2],
    clip: [f32; 2],
    cur: [f32; 2],
    z: f32,
    style: u8,
    cur_yl: f32,
    color: [u8; 3],
    center: bool,
    no_smooth: bool,
}

/// `Style` to blend flags (`0x10391a02`, `0x1038ff41`).
fn style_flags(style: u8) -> u32 {
    match style {
        STY_TRANSLUCENT => CanvasTile::TRANSLUCENT,
        STY_MODULATED => CanvasTile::MODULATED,
        _ => 0,
    }
}

/// Glyph flags (`0x10390d7f`, `0x1038ff62`): `STY_None` text is invisible.
fn text_flags(style: u8) -> u32 {
    let blend = if style == STY_NONE {
        CanvasTile::INVISIBLE
    } else {
        style_flags(style)
    };
    blend | CanvasTile::MASKED | CanvasTile::NO_SMOOTH | PF_TEXT_UNKNOWN
}

fn float_argument(arguments: &[Value], index: usize) -> f32 {
    match arguments.get(index) {
        Some(Value::Float(value)) if value.is_finite() => *value,
        Some(Value::Int(value)) => *value as f32,
        Some(Value::Byte(value)) => f32::from(*value),
        _ => 0.0,
    }
}

fn string_argument(argument: Option<&Value>) -> String {
    match argument {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use openhp1_package::ObjectReference;
    use openhp1_texture::{Font, FontCharacter, FontPage};

    use super::{CanvasFont, CanvasOutput, CanvasState, CanvasTile, RuntimeObject};

    fn page_texture() -> RuntimeObject {
        RuntimeObject {
            package: Arc::from("Fonts"),
            export_index: 7,
        }
    }

    /// Every glyph is 10 wide and 12 tall at `StartV` 1, with a 5-wide space.
    fn font() -> CanvasFont {
        let characters = (0..128)
            .map(|code| FontCharacter {
                start_u: code * 10,
                start_v: 1,
                u_size: if code == i32::from(b' ') { 5 } else { 10 },
                v_size: 12,
            })
            .collect();
        CanvasFont {
            font: Font {
                pages: vec![FontPage {
                    texture: ObjectReference::None,
                    characters,
                }],
                characters_per_page: 128,
                unparsed_tail: Vec::new(),
            },
            pages: vec![Some(page_texture())],
        }
    }

    fn canvas(cur: [f32; 2], clip_x: f32) -> CanvasState {
        CanvasState {
            font: None,
            med_font: None,
            big_fonts: [None, None],
            space: [0.0; 2],
            org: [0.0; 2],
            clip: [clip_x, 480.0],
            cur,
            z: 1.0,
            style: 1,
            cur_yl: 0.0,
            color: [255; 3],
            center: false,
            no_smooth: false,
        }
    }

    fn output() -> CanvasOutput {
        CanvasOutput {
            frame: [640.0, 480.0],
            tiles: Vec::new(),
            actors: Vec::new(),
        }
    }

    #[test]
    fn wraps_at_the_last_word_that_fits_and_moves_down_each_line() {
        let mut output = output();
        let mut state = canvas([0.0, 0.0], 50.0);
        // "ab cd" is 45 wide; "ab cd ef" would be 80.
        let size = output.wrapped_print(&mut state, &font(), 1, false, "ab cd ef", 0);
        assert_eq!(size, (45, 24));
        assert_eq!(state.cur, [0.0, 24.0]);
        let rows = output
            .tiles
            .iter()
            .map(|tile| (tile.x, tile.y))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                (0.0, 0.0),
                (10.0, 0.0),
                (20.0, 0.0),
                (25.0, 0.0),
                (35.0, 0.0),
                (0.0, 12.0),
                (10.0, 12.0),
            ]
        );
        // Glyphs sample one texel above their rectangle.
        assert_eq!(output.tiles[0].v, 0.0);
        assert_eq!(output.tiles[0].u, f32::from(b'a') * 10.0);
    }

    #[test]
    fn a_first_word_too_long_for_the_line_breaks_mid_word() {
        let mut output = output();
        let mut state = canvas([0.0, 0.0], 25.0);
        let size = output.wrapped_print(&mut state, &font(), 0, false, "abcd", 0);
        assert_eq!(size, (20, 24));
        assert!(output.tiles.is_empty(), "STY_None only measures");
    }

    #[test]
    fn centred_text_is_centred_on_the_cursor() {
        let mut output = output();
        let mut state = canvas([100.0, 0.0], 640.0);
        output.wrapped_print(&mut state, &font(), 1, true, "abcd", 0);
        assert_eq!(output.tiles[0].x, 80.0);
    }

    #[test]
    fn text_after_a_line_break_is_dropped() {
        let mut output = output();
        let mut state = canvas([0.0, 0.0], 640.0);
        let size = output.wrapped_print(&mut state, &font(), 1, false, "ab\ncd", 0);
        assert_eq!(size, (20, 12));
        assert_eq!(output.tiles.len(), 2);
    }

    #[test]
    fn uncentred_widths_include_the_starting_cursor() {
        let mut output = output();
        let mut state = canvas([30.0, 0.0], 640.0);
        let size = output.wrapped_print(&mut state, &font(), 1, false, "ab", 0);
        assert_eq!(size, (50, 12));
    }

    #[test]
    fn tiles_are_cropped_to_the_frame_with_scaled_uvs() {
        let mut output = output();
        output.push_tile(
            page_texture(),
            [-10.0, 470.0, 40.0, 20.0],
            [0.0, 0.0, 80.0, 40.0],
            [255; 3],
            0,
            1.0,
        );
        output.push_tile(
            page_texture(),
            [640.0, 0.0, 10.0, 10.0],
            [0.0, 0.0, 10.0, 10.0],
            [255; 3],
            0,
            1.0,
        );
        assert_eq!(output.tiles.len(), 1, "off-frame tiles are rejected");
        let CanvasTile {
            x,
            y,
            xl,
            yl,
            u,
            v,
            ul,
            vl,
            ..
        } = output.tiles[0];
        assert_eq!([x, y, xl, yl], [0.0, 470.0, 30.0, 10.0]);
        assert_eq!([u, v, ul, vl], [20.0, 0.0, 60.0, 20.0]);
    }
}
