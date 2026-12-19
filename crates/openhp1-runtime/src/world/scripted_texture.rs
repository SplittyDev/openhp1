//! `ScriptedTexture`'s `RenderTexture` event and the text natives script
//! draws on the texture with (HP2 `Engine.dll`).

use super::*;

const SCRIPTED_DRAW_COLORED_TEXT: u16 = 474;
const SCRIPTED_TEXT_SIZE: u16 = 476;

pub(super) fn is_scripted_texture_native(index: u16) -> bool {
    matches!(index, SCRIPTED_DRAW_COLORED_TEXT | SCRIPTED_TEXT_SIZE)
}

/// One glyph `DrawColoredText` passes to `UScriptedTexture::DrawTile` with
/// `bMasked` and `bUseColor`: the destination rectangle on `texture`, the
/// glyph rectangle on the font `page`, and the `FontColor` the texture's
/// palette resolves with `BestMatch`. All coordinates are in texels.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptedTextureDraw {
    pub texture: RuntimeObject,
    pub page: RuntimeObject,
    pub x: f32,
    pub y: f32,
    pub xl: f32,
    pub yl: f32,
    pub u: f32,
    pub v: f32,
    pub ul: f32,
    pub vl: f32,
    /// `FontColor`'s red, green, blue, and alpha bytes.
    pub color: [u8; 4],
}

impl ScriptRuntime {
    /// Runs `UScriptedTexture::Tick`'s event (HP2 `0x10426780`): when script
    /// has set the texture's `NotifyActor`, calls its `RenderTexture(Tex)`
    /// and returns the glyphs script drew. The caller restores the texture's
    /// source image before applying them, as `Tick` does.
    pub fn render_scripted_texture(
        &mut self,
        texture: &RuntimeObject,
    ) -> DispatchResult<(Vec<ScriptedTextureDraw>, Vec<ActorAction>)> {
        let object = ObjectId {
            package: Arc::clone(&texture.package),
            export_index: texture.export_index,
        };
        let Some((class, instance)) = self.object_instances.get(&object).cloned() else {
            return Ok((Vec::new(), Vec::new()));
        };
        let class = self.resolved_object(&class)?;
        let notify = match self.instance_property(&class, &instance, "NotifyActor")? {
            Some(StoredValue::Object(Some(notify))) => notify,
            _ => return Ok((Vec::new(), Vec::new())),
        };
        let Some(actor) = self.object_actors.get(&notify).copied() else {
            return Ok((Vec::new(), Vec::new()));
        };
        let Some(actor_class) = self.actor_classes.get(&actor).cloned() else {
            return Ok((Vec::new(), Vec::new()));
        };
        let handle = self.object_handle(object)?;
        self.scripted_texture_draws.clear();
        let actions = self.dispatch_event_with_arguments(
            actor,
            Path::new(actor_class.package.as_ref()),
            actor_class.export_index,
            "RenderTexture",
            &[Value::Object(handle)],
        );
        let draws = std::mem::take(&mut self.scripted_texture_draws);
        Ok((draws, actions?))
    }

    /// Runs a `ScriptedTexture` native on `texture` and returns its `out`
    /// arguments by parameter index.
    pub(super) fn scripted_texture_native(
        &mut self,
        texture: &ObjectId,
        index: u16,
        arguments: &[Value],
    ) -> DispatchResult<Vec<(usize, Value)>> {
        match index {
            SCRIPTED_TEXT_SIZE => self.scripted_text_size(arguments),
            SCRIPTED_DRAW_COLORED_TEXT => {
                self.scripted_draw_colored_text(texture, arguments)?;
                Ok(Vec::new())
            }
            _ => Err(DispatchError::UnresolvedObject {
                message: format!("ScriptedTexture native {index} is not implemented"),
            }),
        }
    }

    /// `TextSize(Text, out XL, out YL, Font)` (`0x10427fb0`): the summed
    /// width and tallest height of the characters with a glyph. Without a
    /// font the native only logs, leaving `XL` and `YL` unchanged.
    fn scripted_text_size(&mut self, arguments: &[Value]) -> DispatchResult<Vec<(usize, Value)>> {
        let Some(font) = self.scripted_font(arguments.get(3))? else {
            return Ok(Vec::new());
        };
        let text = match arguments.first() {
            Some(Value::String(text)) => text.as_str(),
            _ => "",
        };
        let (width, height) = text_extent(&font, text);
        Ok(vec![
            (1, Value::Float(width as f32)),
            (2, Value::Float(height as f32)),
        ])
    }

    /// `DrawColoredText(X, Y, Text, Font, FontColor)` (`0x10427a90`): draws
    /// each glyph at the rounded `X`, `Y` plus the widths drawn so far.
    /// Characters without a glyph or page texture draw nothing and do not
    /// advance. Without a font the native only logs.
    fn scripted_draw_colored_text(
        &mut self,
        texture: &ObjectId,
        arguments: &[Value],
    ) -> DispatchResult<()> {
        let Some(font) = self.scripted_font(arguments.get(3))? else {
            return Ok(());
        };
        let coordinate = |index: usize| match arguments.get(index) {
            Some(Value::Float(value)) => fistp(*value),
            Some(Value::Int(value)) => *value,
            _ => 0,
        };
        let (x, y) = (coordinate(0), coordinate(1));
        let text = match arguments.get(2) {
            Some(Value::String(text)) => text.as_str(),
            _ => "",
        };
        let color = match arguments.get(4) {
            Some(Value::Struct(fields)) => {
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
                [byte("R"), byte("G"), byte("B"), byte("A")]
            }
            _ => [0; 4],
        };
        let texture = RuntimeObject {
            package: Arc::clone(&texture.package),
            export_index: texture.export_index,
        };
        let draws = text_glyphs(&font, &texture, x, y, text, color);
        self.scripted_texture_draws.extend(draws);
        Ok(())
    }

    fn scripted_font(
        &mut self,
        argument: Option<&Value>,
    ) -> DispatchResult<Option<Arc<canvas::CanvasFont>>> {
        let Some(Value::Object(handle)) = argument else {
            return Ok(None);
        };
        if *handle <= 0 {
            return Ok(None);
        }
        let font = self.object_for_handle(*handle)?;
        self.canvas_font(&font)
    }
}

/// `TextSize`'s extent: the summed width and tallest height of the
/// characters with a glyph.
fn text_extent(font: &canvas::CanvasFont, text: &str) -> (i32, i32) {
    let (mut width, mut height) = (0_i32, 0);
    for code in text.encode_utf16() {
        if let Some((_, glyph)) = font.scripted_glyph(u32::from(code)) {
            width = width.wrapping_add(glyph.u_size);
            height = height.max(glyph.v_size);
        }
    }
    (width, height)
}

/// `DrawColoredText`'s glyphs, left to right from `(x, y)`. A character
/// without a glyph or page texture draws nothing and does not advance.
fn text_glyphs(
    font: &canvas::CanvasFont,
    texture: &RuntimeObject,
    x: i32,
    y: i32,
    text: &str,
    color: [u8; 4],
) -> Vec<ScriptedTextureDraw> {
    let mut draws = Vec::new();
    let mut cursor = 0_i32;
    for code in text.encode_utf16() {
        let Some((Some(page), glyph)) = font.scripted_glyph(u32::from(code)) else {
            continue;
        };
        draws.push(ScriptedTextureDraw {
            texture: texture.clone(),
            page,
            x: x.wrapping_add(cursor) as f32,
            y: y as f32,
            xl: glyph.u_size as f32,
            yl: glyph.v_size as f32,
            u: glyph.start_u as f32,
            v: glyph.start_v as f32,
            ul: glyph.u_size as f32,
            vl: glyph.v_size as f32,
            color,
        });
        cursor = cursor.wrapping_add(glyph.u_size);
    }
    draws
}

/// x87 `fistp` under the default round-to-nearest-even mode; NaN and values
/// outside `i32` give the integer indefinite `0x80000000`.
pub(in crate::world) fn fistp(value: f32) -> i32 {
    let rounded = value.round_ties_even();
    if rounded.is_finite() && rounded >= i32::MIN as f32 && rounded < 2_147_483_648.0 {
        rounded as i32
    } else {
        i32::MIN
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use openhp1_package::ObjectReference;
    use openhp1_texture::{Font, FontCharacter, FontPage};

    use super::{RuntimeObject, canvas::CanvasFont, fistp, text_extent, text_glyphs};

    fn object(package: &str, export_index: usize) -> RuntimeObject {
        RuntimeObject {
            package: Arc::from(package),
            export_index,
        }
    }

    /// Two 4-glyph pages: code 1 is 7x9, every other glyph 5x6, and the
    /// second page has no texture.
    fn font() -> CanvasFont {
        let page = || FontPage {
            texture: ObjectReference::None,
            characters: (0..4)
                .map(|code| FontCharacter {
                    start_u: code * 8,
                    start_v: 2,
                    u_size: if code == 1 { 7 } else { 5 },
                    v_size: if code == 1 { 9 } else { 6 },
                })
                .collect(),
        };
        CanvasFont {
            font: Font {
                pages: vec![page(), page()],
                characters_per_page: 4,
                unparsed_tail: Vec::new(),
            },
            pages: vec![Some(object("Fonts", 3)), None],
        }
    }

    #[test]
    fn text_extent_sums_widths_and_keeps_the_tallest_glyph() {
        let text: String = [0_u8, 1, 2, 5, 9]
            .iter()
            .map(|&code| char::from(code))
            .collect();
        // Code 5 is glyph 1 of the textureless page, which still counts;
        // code 9 has no page.
        assert_eq!(text_extent(&font(), &text), (5 + 7 + 5 + 7, 9));
    }

    #[test]
    fn text_glyphs_advance_only_over_drawn_glyphs() {
        let text: String = [1_u8, 5, 2].iter().map(|&code| char::from(code)).collect();
        let texture = object("Scripted", 1);
        let draws = text_glyphs(&font(), &texture, 10, 20, &text, [1, 2, 3, 4]);
        assert_eq!(draws.len(), 2);
        assert_eq!(
            (
                draws[0].x,
                draws[0].y,
                draws[0].xl,
                draws[0].yl,
                draws[0].u,
                draws[0].v
            ),
            (10.0, 20.0, 7.0, 9.0, 8.0, 2.0)
        );
        assert_eq!((draws[1].x, draws[1].u, draws[1].ul), (17.0, 16.0, 5.0));
        assert!(draws.iter().all(|draw| draw.page == object("Fonts", 3)
            && draw.texture == texture
            && draw.color == [1, 2, 3, 4]));
    }

    #[test]
    fn fistp_rounds_half_to_even_and_saturates_to_indefinite() {
        assert_eq!((fistp(2.5), fistp(3.5), fistp(-0.5)), (2, 4, 0));
        assert_eq!(fistp(f32::NAN), i32::MIN);
        assert_eq!(fistp(3.0e9), i32::MIN);
    }
}
