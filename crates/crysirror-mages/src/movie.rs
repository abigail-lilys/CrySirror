// SPDX-License-Identifier: MPL-2.0
//! The two movie players, and what they ask of the host.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Play {
        player: usize,
        id: u32,
        looping: bool,
    },
    Stop {
        player: usize,
    },
    Pause {
        player: usize,
        paused: bool,
    },
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Player {
    /// The file, from the start of a movie until it is stopped.
    pub id: Option<u32>,
    /// Whether the player may end it.
    pub cancellable: bool,
    /// Frames since it was asked to end.
    pub cancelling: i32,
}

#[derive(Default)]
pub struct Movies {
    pub players: [Player; 2],
    pub requests: Vec<Request>,
}

impl Movies {
    pub fn play(&mut self, player: usize, id: u32, looping: bool, cancellable: bool) {
        self.players[player] = Player {
            id: Some(id),
            cancellable,
            cancelling: 0,
        };
        self.requests.push(Request::Play {
            player,
            id,
            looping,
        });
    }

    /// Holds or goes on with what plays.
    pub fn pause(&mut self, paused: bool) {
        for (player, movie) in self.players.iter().enumerate() {
            if movie.id.is_some() {
                self.requests.push(Request::Pause { player, paused });
            }
        }
    }

    pub fn stop(&mut self, player: usize) {
        if self.players[player].id.take().is_some() {
            self.requests.push(Request::Stop { player });
        }
    }
}
