// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use tectrun_core::messages::Message;

fn main() {
    let _ = Message::RequiredCommandIsMissing { command: "curl" };
}
