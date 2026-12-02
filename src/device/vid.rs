use crate::{frontend::EmulatorState, memory::Memory};

pub const CONTENT_WIDTH: u8 = 160;
pub const HIRES_WIDTH: u16 = 2 * CONTENT_WIDTH as u16;
pub const CONTENT_HEIGHT: u8 = 200;
pub const BORDER_X: u32 = 4;
pub const BORDER_Y: u32 = 8;
pub const WIDTH: u32 = HIRES_WIDTH as u32 + 2 * BORDER_X;
pub const HEIGHT: u32 = CONTENT_HEIGHT as u32 + 2 * BORDER_Y;

#[repr(C)]
#[derive(Debug, Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Color {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl Default for Color {
    fn default() -> Self {
        Color::BLACK
    }
}

impl Color {
    pub const TRANSPARENT: Self = Self::argb(0x00000000);
    pub const BLACK: Self = Self::rgb(0x000000);
    pub const WHITE: Self = Self::rgb(0xffffff);
    pub const RED: Self = Self::rgb(0xcc0000);
    pub const GREEN: Self = Self::rgb(0x33ff66);
    pub const BLUE: Self = Self::rgb(0x0d0066);
    pub const YELLOW: Self = Self::rgb(0xffe699);
    pub const PURPLE: Self = Self::rgb(0xcc0099);
    pub const CYAN: Self = Self::rgb(0x99ffd9);
    pub const ORANGE: Self = Self::rgb(0xffbf99);
    pub const BROWN: Self = Self::rgb(0xcc4d00);
    pub const GRAY: Self = Self::rgb(0x999999);
    pub const LIGHT_GRAY: Self = Self::rgb(0xcccccc);
    pub const DARK_GRAY: Self = Self::rgb(0x666666);
    pub const LIGHT_RED: Self = Self::rgb(0xff9999);
    pub const LIGHT_GREEN: Self = Self::rgb(0x99ffb3);
    pub const LIGHT_BLUE: Self = Self::rgb(0xa699ff);

    pub const DEFAULT_PALETTE: [Self; 16] = [
        Self::BLACK,
        Self::WHITE,
        Self::RED,
        Self::CYAN,
        Self::PURPLE,
        Self::GREEN,
        Self::BLUE,
        Self::YELLOW,
        Self::ORANGE,
        Self::BROWN,
        Self::LIGHT_RED,
        Self::DARK_GRAY,
        Self::GRAY,
        Self::LIGHT_GREEN,
        Self::LIGHT_BLUE,
        Self::LIGHT_GRAY,
    ];

    pub const ALTERNATIVE_PALETTE: [Self; 16] = [
        Self::rgb(0x000000), // black
        Self::rgb(0xffffff), // white
        Self::rgb(0x880000), // red
        Self::rgb(0xaaffee), // cyan
        Self::rgb(0xcc44cc), // purple
        Self::rgb(0x00cc55), // green
        Self::rgb(0x0000aa), // blue
        Self::rgb(0xeeee77), // yellow
        Self::rgb(0xdd8855), // orange
        Self::rgb(0x664400), // brown
        Self::rgb(0xff7777), // light red
        Self::rgb(0x333333), // dark gray
        Self::rgb(0x777777), // gray
        Self::rgb(0xaaff66), // light green
        Self::rgb(0x0088ff), // light blue
        Self::rgb(0xbbbbbb), // light gray
    ];

    pub const fn rgb(color: u32) -> Self {
        Self {
            r: ((color >> 16) & 0xFF) as u8,
            g: ((color >> 8) & 0xFF) as u8,
            b: (color & 0xFF) as u8,
            a: 255,
        }
    }

    pub const fn argb(color: u32) -> Self {
        Self {
            r: ((color >> 16) & 0xFF) as u8,
            g: ((color >> 8) & 0xFF) as u8,
            b: (color & 0xFF) as u8,
            a: ((color >> 24) & 0xFF) as u8,
        }
    }

    pub const fn from_floats(color: [f32; 3]) -> Self {
        Self {
            r: (color[0] * 255.0) as u8,
            g: (color[0] * 255.0) as u8,
            b: (color[0] * 255.0) as u8,
            a: 255,
        }
    }

    pub const fn to_floats(&self) -> [f32; 3] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
        ]
    }

    pub const fn to_floats_with_alpha(&self) -> [f32; 4] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        ]
    }
}

#[derive(Debug, Default, Copy, Clone)]
pub(crate) struct CharacterRenderData {
    pub screen_x: Option<u8>,
    pub screen_y: Option<u8>,
    pub screen_memory_base_override: Option<u16>,
    pub character_index_override: Option<u8>,
    pub character_data_base_address_override: Option<u16>,
    pub character_data_address_override: Option<u16>,
    pub color_data_base_address_override: Option<u16>,
    pub local_color_1_index_override: Option<u8>,
    pub local_color_2_index_override: Option<u8>,
    pub global_color_1_index_override: Option<u8>,
    pub global_color_2_index_override: Option<u8>,
    pub palette_override: Option<[Color; 16]>,
    pub local_color_1_override: Option<Color>,
    pub local_color_2_override: Option<Color>,
    pub global_color_1_override: Option<Color>,
    pub global_color_2_override: Option<Color>,
}

pub(crate) fn render_character<M: Memory>(
    state: &mut EmulatorState<M>,
    render_data: CharacterRenderData,
    raw_pixels: &mut [Color],
) {
    let color = state.cpu.memory.read_u8(0xD002);
    let base = state.cpu.memory.read_u8(0xD003);
    let screen_colors = state.cpu.memory.read_u8(0xD005);

    let screen_memory_base = render_data
        .screen_memory_base_override
        .unwrap_or_else(|| 0xA000u16.wrapping_add(0x400 * (base >> 4) as u16));
    let character_memory_base = render_data
        .character_data_base_address_override
        .unwrap_or_else(|| 0xA000u16.wrapping_add(0x800 * (base & 0xF) as u16));
    let color_memory_base = render_data
        .color_data_base_address_override
        .unwrap_or_else(|| 0xA000u16.wrapping_add(0x400 * (color >> 4) as u16));

    let screen_index = (render_data.screen_x.unwrap_or(0) % 40) as u16
        + 40 * (render_data.screen_y.unwrap_or(0) % 25) as u16;
    let character_index = render_data.character_index_override.unwrap_or_else(|| {
        state
            .cpu
            .memory
            .read_u8(screen_memory_base.wrapping_add(screen_index))
    });
    let character_memory_start = render_data
        .character_data_address_override
        .unwrap_or_else(|| character_memory_base.wrapping_add(8 * character_index as u16));

    let palette = render_data.palette_override.unwrap_or(state.palette);
    let local_colors = state
        .cpu
        .memory
        .read_u8(color_memory_base.wrapping_add(screen_index));
    let local_color_1 = render_data.local_color_1_override.unwrap_or_else(|| {
        palette[(render_data
            .local_color_1_index_override
            .unwrap_or(local_colors)
            & 0xF) as usize]
    });
    let local_color_2 = render_data.local_color_2_override.unwrap_or_else(|| {
        palette[(render_data
            .local_color_2_index_override
            .unwrap_or(local_colors >> 4)
            & 0xF) as usize]
    });
    let global_color_1 = render_data.global_color_1_override.unwrap_or_else(|| {
        palette[(render_data
            .global_color_1_index_override
            .unwrap_or(screen_colors)
            & 0xF) as usize]
    });

    let global_color_2 = render_data.global_color_2_override.unwrap_or_else(|| {
        palette[(render_data
            .global_color_2_index_override
            .unwrap_or(screen_colors >> 4)
            & 0xF) as usize]
    });

    // TODO: row effects
    for y in 0u16..8 {
        let character_data_row = state
            .cpu
            .memory
            .read_u8(character_memory_start.wrapping_add(y));
        for x in 0u16..4 {
            let character_data_pixel = (character_data_row >> (2 * (3 - x))) & 0x3;
            let color = match character_data_pixel {
                0 => local_color_1,
                1 => local_color_2,
                2 => global_color_1,
                3 => global_color_2,
                _ => unreachable!(),
            };
            raw_pixels[2 * x as usize + 8 * y as usize] = color;
            raw_pixels[2 * x as usize + 8 * y as usize + 1] = color;
        }
    }
}

#[derive(Debug, Default, Copy, Clone)]
pub(crate) struct SpriteRenderData {
    pub sprite_index: Option<u8>,
    pub background_color: Option<Color>,
    pub background_color_index: Option<u8>,
    pub sprite_bank_index_override: Option<u8>,
    pub sprite_bank_start_override: Option<u16>,
    pub sprite_data_start_override: Option<u16>,
    pub sprite_pos_x_override: Option<u8>,
    pub sprite_pos_y_override: Option<u8>,
    pub sprite_location_override: Option<u16>,
    pub sprite_common_color_index_override: Option<u8>,
    pub sprite_color_1_index_override: Option<u8>,
    pub sprite_color_2_index_override: Option<u8>,
    pub palette_override: Option<[Color; 16]>,
    pub sprite_common_color_override: Option<Color>,
    pub sprite_color_1_override: Option<Color>,
    pub sprite_color_2_override: Option<Color>,
}

pub(crate) fn render_sprite<M: Memory>(
    state: &mut EmulatorState<M>,
    render_data: SpriteRenderData,
    raw_pixels: &mut [Color],
) {
    let sprite = state.cpu.memory.read_u8(0xD006);

    let palette = render_data.palette_override.unwrap_or(state.palette);
    let background_color = render_data
        .background_color
        .or_else(|| {
            render_data
                .background_color_index
                .map(|i| palette[i as usize])
        })
        .unwrap_or(Color::TRANSPARENT);
    let sprite_common_color = render_data.sprite_common_color_override.unwrap_or_else(|| {
        palette[(render_data
            .sprite_common_color_index_override
            .unwrap_or(sprite)
            & 0xF) as usize]
    });

    let sprite_bank_index = render_data
        .sprite_bank_index_override
        .unwrap_or(sprite >> 4)
        & 0xF;
    let sprite_bank_start = render_data
        .sprite_bank_start_override
        .unwrap_or(0xD080u16.wrapping_add(0x20 * sprite_bank_index as u16));

    let sprite_data_start = render_data.sprite_data_start_override.unwrap_or_else(|| {
        sprite_bank_start.wrapping_add(4 * (render_data.sprite_index.unwrap_or(0) % 8) as u16)
    });
    let sprite_pos_x = render_data
        .sprite_pos_x_override
        .unwrap_or_else(|| state.cpu.memory.read_u8(sprite_data_start.wrapping_add(0)));
    let sprite_pos_y = render_data
        .sprite_pos_y_override
        .unwrap_or_else(|| state.cpu.memory.read_u8(sprite_data_start.wrapping_add(1)));
    let sprite_colors = state.cpu.memory.read_u8(sprite_data_start.wrapping_add(2));
    let sprite_location = render_data.sprite_location_override.unwrap_or_else(|| {
        0xA000u16
            .wrapping_add(0x40 * state.cpu.memory.read_u8(sprite_data_start.wrapping_add(3)) as u16)
    });

    let sprite_color_1 = render_data.sprite_color_1_override.unwrap_or_else(|| {
        palette[(render_data
            .sprite_color_1_index_override
            .unwrap_or(sprite_colors)
            & 0xF) as usize]
    });
    let sprite_color_2 = render_data.sprite_color_2_override.unwrap_or_else(|| {
        palette[(render_data
            .sprite_color_2_index_override
            .unwrap_or(sprite_colors >> 4)
            & 0xF) as usize]
    });

    // TODO: row effects
    let _ = (sprite_pos_x, sprite_pos_y);
    for y in 0u16..21 {
        for x in 0u16..12 {
            let sprite_pixel_index = x + 12 * y;
            let sprite_byte_index = sprite_pixel_index / 4;
            let sprite_byte_bit_shift = 2 * (3 - (sprite_pixel_index % 4));
            let sprite_pixel_data = (state
                .cpu
                .memory
                .read_u8(sprite_location.wrapping_add(sprite_byte_index))
                >> sprite_byte_bit_shift)
                & 0x3;
            let color = match sprite_pixel_data {
                0 => background_color,
                1 => sprite_color_1,
                2 => sprite_color_2,
                3 => sprite_common_color,
                _ => unreachable!(),
            };
            raw_pixels[2 * x as usize + 24 * y as usize] = color;
            raw_pixels[2 * x as usize + 24 * y as usize + 1] = color;
        }
    }
}

pub(crate) fn render_pixels<M: Memory>(state: &mut EmulatorState<M>, raw_pixels: &mut [Color]) {
    let memory = &mut state.cpu.memory;
    let (
        disable_video,
        enable_v_scroll,
        enable_h_scroll,
        enable_row_effects,
        bitmap_mode,
        hires_mode,
    ) = {
        let control = memory.read_u8(0xD001);
        let hires_mode = (control & 0x20) != 0;
        (
            (control & 0x1) != 0,
            (control & 0x2) != 0 && !hires_mode,
            (control & 0x4) != 0 && !hires_mode,
            (control & 0x8) != 0,
            (control & 0x10) != 0,
            hires_mode,
        )
    };

    let color = memory.read_u8(0xD002);
    raw_pixels.fill(state.palette[(color & 0xF) as usize]); // fill with border color
    let color_memory_start = 0xA000u16.wrapping_add(0x400 * (color >> 4) as u16);

    if disable_video {
        return;
    }

    // these depend on the fine scrolling state
    let width = {
        let w = CONTENT_WIDTH as u16 - if enable_h_scroll { 2 * 4 } else { 0 };
        if hires_mode { w * 2 } else { w }
    };
    let height = CONTENT_HEIGHT - if enable_v_scroll { 8 } else { 0 };
    let border_x = BORDER_X as usize + if enable_h_scroll { 2 * 2 } else { 0 };
    let border_y = BORDER_Y as usize + if enable_v_scroll { 4 } else { 0 };

    let mut base = memory.read_u8(0xD003); // editable via 00 row effect
    let mut scroll = memory.read_u8(0xD004); // editable via 01 row effect
    let mut screen_colors = memory.read_u8(0xD005); // editable via 10 row effect
    let mut sprite = memory.read_u8(0xD006); // editable via 11 row effect

    let mut render_line =
        |y: u16, memory: &mut M, base: u8, scroll: u8, screen_colors: u8, sprite: u8| {
            let screen_memory_start = 0xA000u16.wrapping_add(0x400 * (base >> 4) as u16);
            let character_memory_start = 0xA000u16.wrapping_add(0x800 * (base & 0xF) as u16);
            let v_scroll_amount = if enable_v_scroll { scroll & 0x7 } else { 0 };
            let h_scroll_amount = if enable_h_scroll {
                (scroll >> 4) & 0x3
            } else {
                0
            };

            for x in 0..width {
                let scrolled_x = x + h_scroll_amount as u16;
                let scrolled_y = y + v_scroll_amount as u16;

                let tile_x = scrolled_x / if hires_mode { 8 } else { 4 };
                let tile_y = scrolled_y / 8;
                let tile_index = tile_y * 40 + tile_x;

                let in_tile_x = scrolled_x % if hires_mode { 8 } else { 4 };
                let in_tile_y = scrolled_y % 8;

                let palette_index = if hires_mode {
                    // background, fine scroll & sprites are disabled
                    let character_data_row = if bitmap_mode {
                        memory.read_u8(screen_memory_start.wrapping_add(8 * tile_index + in_tile_y))
                    } else {
                        let character =
                            memory.read_u8(screen_memory_start.wrapping_add(tile_index));
                        memory.read_u8(
                            character_memory_start.wrapping_add(8 * character as u16 + in_tile_y),
                        )
                    };
                    let local_colors = memory.read_u8(color_memory_start.wrapping_add(tile_index));
                    let character_data_pixel = (character_data_row >> (7 - in_tile_x)) & 0x1;
                    match character_data_pixel {
                        0 => local_colors & 0xF,
                        1 => local_colors >> 4,
                        _ => unreachable!(),
                    }
                } else {
                    // background
                    let character_data_row = if bitmap_mode {
                        memory.read_u8(screen_memory_start.wrapping_add(8 * tile_index + in_tile_y))
                    } else {
                        let character =
                            memory.read_u8(screen_memory_start.wrapping_add(tile_index));
                        memory.read_u8(
                            character_memory_start.wrapping_add(8 * character as u16 + in_tile_y),
                        )
                    };
                    let local_colors = memory.read_u8(color_memory_start.wrapping_add(tile_index));
                    let character_data_pixel = (character_data_row >> (2 * (3 - in_tile_x))) & 0x3;
                    let mut palette_index = match character_data_pixel {
                        0 => local_colors & 0xF,
                        1 => local_colors >> 4,
                        2 => screen_colors & 0xF,
                        3 => screen_colors >> 4,
                        _ => unreachable!(),
                    };

                    // sprites
                    const SPRITE_WIDTH: u8 = 12;
                    const SPRITE_HEIGHT: u8 = 21;

                    let sprite_common_color = sprite & 0xF;
                    let sprite_bank_start = 0xD080u16.wrapping_add(0x20 * ((sprite >> 4) as u16));
                    for sprite_index in 0..8 {
                        let sprite_data_start = sprite_bank_start.wrapping_add(4 * sprite_index);

                        let sprite_pos_x = memory.read_u8(sprite_data_start);
                        let min_x = (sprite_pos_x as i16) - (SPRITE_WIDTH as i16);
                        let max_x = sprite_pos_x as i16;
                        if !(min_x..max_x).contains(&(x as i16)) {
                            continue;
                        }

                        let sprite_pos_y = memory.read_u8(sprite_data_start.wrapping_add(1));
                        let min_y = (sprite_pos_y as i16) - (SPRITE_HEIGHT as i16);
                        let max_y = sprite_pos_y as i16;
                        if !(min_y..max_y).contains(&(y as i16)) {
                            continue;
                        }

                        let sprite_colors = memory.read_u8(sprite_data_start.wrapping_add(2));
                        let sprite_location = 0xA000u16.wrapping_add(
                            0x40 * memory.read_u8(sprite_data_start.wrapping_add(3)) as u16,
                        );

                        let in_sprite_x = (x as i16 - min_x) as u8;
                        let in_sprite_y = (y as i16 - min_y) as u8;
                        let sprite_pixel_index = in_sprite_y * SPRITE_WIDTH + in_sprite_x;
                        let sprite_byte_index = sprite_pixel_index / 4;
                        let sprite_byte_bit_shift = 2 * (3 - (sprite_pixel_index % 4));
                        let sprite_pixel_data = (memory
                            .read_u8(sprite_location.wrapping_add(sprite_byte_index as u16))
                            >> sprite_byte_bit_shift)
                            & 0x3;
                        match sprite_pixel_data {
                            0 => {} // transparent
                            1 => palette_index = sprite_colors & 0xF,
                            2 => palette_index = sprite_colors >> 4,
                            3 => palette_index = sprite_common_color,
                            _ => unreachable!(),
                        };
                    }

                    palette_index
                };

                let target_color = state.palette[palette_index as usize];
                if hires_mode {
                    let target_pos =
                        (y as usize + border_y) * WIDTH as usize + (x as usize + border_x);
                    raw_pixels[target_pos] = target_color;
                } else {
                    let target_pos =
                        (y as usize + border_y) * WIDTH as usize + (2 * x as usize + border_x);
                    raw_pixels[target_pos] = target_color;
                    raw_pixels[target_pos + 1] = target_color;
                }
            }
        };

    for y in 0..height {
        render_line(y as u16, memory, base, scroll, screen_colors, sprite);

        let tile_y = y / 8;
        let in_tile_y = y % 8;
        if enable_row_effects && in_tile_y == 0 {
            for effect_index in 0..32 {
                let effect_control = memory.read_u8(0xD040 + effect_index);
                if effect_control & 0x80 == 0 {
                    continue;
                }
                let row = effect_control & 0x1F;
                if row != tile_y {
                    continue;
                }
                let destination = (effect_control >> 5) & 0x3;
                let effect_data = memory.read_u8(0xD060 + effect_index);
                match destination {
                    0 => base = effect_data,
                    1 => scroll = effect_data,
                    2 => screen_colors = effect_data,
                    3 => sprite = effect_data,
                    _ => unreachable!(),
                }
            }
        }
    }
}
