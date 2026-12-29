// SPDX-License-Identifier: MPL-2.0
//! Sprites of the message window. The menus keep theirs beside their code.

use super::sheet::DATA;
use crate::{
    draw::{Sprite, sprite},
    geometry::{Vec2, vec2},
};

/// The parts of the window and where they are.
pub const MESSAGE_WINDOW: [(Sprite, Vec2); 4] = [
    (sprite(DATA, 1028.0, 309.0, 28.0, 180.0), vec2(101.0, 500.0)),
    (sprite(DATA, 0.0, 309.0, 1027.0, 206.0), vec2(127.0, 500.0)),
    (
        sprite(DATA, 1058.0, 309.0, 28.0, 180.0),
        vec2(1153.0, 500.0),
    ),
    (sprite(DATA, 371.0, 121.0, 48.0, 46.0), vec2(1001.0, 646.0)),
];
/// Left end, the part that repeats, and right end.
pub const NAME_TAG: [Sprite; 3] = [
    sprite(DATA, 1.0, 266.0, 23.0, 41.0),
    sprite(DATA, 24.0, 266.0, 190.0, 41.0),
    sprite(DATA, 214.0, 266.0, 23.0, 41.0),
];
pub const WAIT_ICON: Sprite = sprite(DATA, 418.0, 276.0, 32.0, 32.0);
