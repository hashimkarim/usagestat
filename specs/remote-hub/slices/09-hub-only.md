# 9. Hub only, Docker and setup

**Unlocks:** a self-hosted hub on a home server or small VPS, reachable from anywhere.

- A switch for collecting, separate from the hub. A hub that does not collect needs no
  providers or logins and does not list itself.
- A Docker image that starts this way and keeps its certificate, ID and reports in one volume.
  Inside a container the hub cannot see its outside address, so it must be given one:
  `--address` needs a form that says the hub's own certificate answers there.
- A short Linux setup that ends by printing a code.

**Verify:** on a clean server with only an IP address and one open port, a laptop on another
network pairs and reads. Replacing the container keeps every peer.
