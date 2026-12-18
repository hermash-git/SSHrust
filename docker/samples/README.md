# Sample outputs

Device outputs used by the keyword highlighting tests (step 18) and to check the
presets by hand on the test server: copy a file to the server, then `cat` it in a
SSHRUST session with the presets on.

- `ip-a.txt`: `ip a` on a Linux host (loopback, container interface, interface down).
- `show-interfaces.txt`: fake Cisco IOS `show interfaces` (up, administratively down,
  errors, MAC addresses in Cisco notation, port-channel).
