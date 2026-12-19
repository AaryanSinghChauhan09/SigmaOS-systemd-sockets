// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

use systemd_sockets::parse_socket_unit;

#[test]
fn parse_socket_unit_extracts_listen_stream() {
    // Arrange
    let unit = "[Socket]\nListenStream=/run/sigmaos.sock\n";

    // Act
    let parsed = parse_socket_unit("sigma.socket", unit);

    // Assert
    assert!(!parsed.listens.is_empty());
}
