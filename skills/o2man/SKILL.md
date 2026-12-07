---
name: o2man
description: Use the o2man CLI to check connectivity to an OpenObserve server, manage its user accounts and built-in roles, and show or reset ingestion and RUM tokens. Use when a task involves OpenObserve users, access, or tokens.
---

# o2man CLI

`o2man` is a command-line client for an OpenObserve server. It covers four areas:

- connection checks (`ping`)
- user accounts and their built-in roles (`users`, `roles`)
- the ingestion passcode and RUM token (`tokens`)

Run `o2man --help` for the full command tree. Run `o2man --skill` to print this guide.

## Setup

The CLI reads its settings from environment variables. Never print their values, paste them into chat, or write them to a file.

| Variable | Required | Meaning |
| --- | --- | --- |
| `OPENOBSERVE_URL` | yes | Server base URL |
| `OPENOBSERVE_ROOT_EMAIL` | yes | Login email for the account the CLI acts as |
| `OPENOBSERVE_ROOT_PASSWORD` | yes | Login password |
| `OPENOBSERVE_ORG` | no | Organization, defaults to `default` |

If the user keeps secrets in a SOPS-encrypted file, inject them into the child process only:

```sh
sops exec-env "$HOME/secrets/secrets.env" 'o2man ping'
```

If the variables are already set in the environment, call `o2man` directly.

## Commands

```sh
o2man ping                          # check reachability and login; lists streams

o2man users list                    # email, then role, tab-separated
o2man users create EMAIL --role ROLE [--first-name N] [--last-name N] --password-stdin
o2man users role EMAIL ROLE         # change a user's role
o2man users remove EMAIL --yes      # remove a user from the organization

o2man roles                         # list the built-in roles

o2man tokens ingestion show         # print the ingestion passcode
o2man tokens ingestion reset --yes  # replace the ingestion passcode
o2man tokens rum show               # print the RUM token (or note that none exists)
o2man tokens rum create             # create a RUM token
o2man tokens rum reset --yes        # replace the RUM token
```

Built-in roles: `root`, `admin`, `editor`, `viewer`, `user`, `service_account`, `sre_agent`.

Custom roles and per-resource permissions are not supported by this server. Permissions are controlled by assigning one of the built-in roles.

## Rules for agents

1. **Check the connection first.** Run `o2man ping` before any other command. If it fails, report the error and stop.
2. **Passwords go through stdin only.** Use `--password-stdin` and pipe the value in. Never put a password on the command line, where it lands in shell history and process lists.
3. **Confirm before destructive actions.** `users remove`, `tokens ingestion reset`, and `tokens rum reset` need `--yes`. Get the user's explicit approval for the specific account or token first. Resetting a token breaks anything still using the old value.
4. **Treat token values as secrets.** Use a token directly in the command that needs it. Do not echo it into logs, commit it, or paste it into chat unless the user asks to see it.
5. **Be careful with `root`.** Do not assign the `root` role, and do not remove or demote the login account, unless the user asks for that exact change.
6. **Use the exit status.** The CLI exits `0` on success and `1` on any error. On error it prints `error: <message>` to stderr. Read that message instead of retrying blindly. Errors such as `OpenObserve returned HTTP 401` mean bad credentials, and `HTTP 403` means the account lacks permission.
7. **Report results without the secrets.** After a successful change, say what changed (for example, "set alice@example.com to viewer"), not the values involved.
