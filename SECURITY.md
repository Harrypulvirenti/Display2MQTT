# Security

## Report a problem

Please report a security problem privately. Open the repository's **Security** tab and choose **Report a vulnerability**.
Don't open a public issue for it and don't post logs, passwords or settings files in public.

Say which version you use, what you did, what happened and what an attacker could gain. A short example helps. Remove
passwords, broker addresses and device serial numbers first.

This is a small project without a paid team or a reward programme, so an answer can take a while.

## Supported versions

There is no release yet. Report problems against `develop`. After release, only the newest version gets security fixes.

## What counts

These are security problems:

- MQTT can do something the [MQTT contract](docs/mqtt.md) doesn't list, or switch to a profile you haven't allowed.
- A password appears in a log, an error, the settings file or a command line.
- The program listens on the network, asks for administrator rights or runs a command or script it received.
- A different Windows account on the PC can read or change your settings through Display2MQTT.
- The installer or a program loads code from a place another account can write to.

These are known limits, not security problems:

- Anyone who can publish to this PC's command topics can switch the profiles you allowed. Protect the broker with sign-in and encryption.
- A program running in your own Windows account can do what you can do, including reading the saved password.
- Without encryption, someone who can watch your network can read the MQTT password and messages.
