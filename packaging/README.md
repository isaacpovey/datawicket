# Releasing DataWicket

A tag starts [release.yml](../.github/workflows/release.yml). It builds, signs, notarizes and checks the app, and leaves a draft on the releases page. Nobody else sees a draft. A person tries it and publishes it.

| Tag | Makes |
|---|---|
| `v0.1.0-rc.1` | A trial of 0.1.0, marked as a pre-release |
| `v0.1.0` | The release |

Both need `version = "0.1.0"` in `Cargo.toml` and a commit on `main`. Anything else stops in the first minute, and so does a missing secret. Nothing is ever released unsigned.

## Secrets

They belong to the GitHub environment `release`, which only tags named `v*` reach. Never make them repository secrets: a workflow on any branch could read those.

To set the environment up again: repository Settings, Environments, `release`, "Deployment branches and tags", "Selected branches and tags", and one rule of the type **Tag** with the pattern `v*`. A rule of the type Branch would let a branch of that name in.

| Name | Holds |
|---|---|
| `DEVELOPER_ID_CERTIFICATE` | The `.p12` with the "Developer ID Application" certificate and its private key, in base64 |
| `DEVELOPER_ID_CERTIFICATE_PASSWORD` | The password of that `.p12` |
| `NOTARY_KEY` | The text of the `.p8` file of an App Store Connect team key with the role Developer |
| `NOTARY_KEY_ID` | Its key ID |
| `NOTARY_ISSUER_ID` | The issuer ID above the list of keys |

```sh
base64 -i certificate.p12 | gh secret set DEVELOPER_ID_CERTIFICATE --env release
gh secret set DEVELOPER_ID_CERTIFICATE_PASSWORD --env release
gh secret set NOTARY_KEY --env release <AuthKey.p8
gh secret set NOTARY_KEY_ID --env release
gh secret set NOTARY_ISSUER_ID --env release
```

- Everyone who can push a `v*` tag can reach the secrets, because the tag brings its own copy of the workflow. Add yourself as a required reviewer of the environment, so that a run waits for you before it gets them. It then asks twice: for the check at the start, and for the signing.
- Everyone who downloads the app can see the name on the certificate.
- The certificate now in use ends on 23 January 2028. Apps signed before that keep working. Replace it with one of the **same team**: the Keychain and the app's trust in its own bridge depend on the team, so with another one people lose access to their saved passwords.
- If a key leaks, revoke the notary key in App Store Connect and the certificate at developer.apple.com. Revoking the certificate stops every copy that was signed with it.

## A trial

```sh
git fetch origin && git tag v0.1.0-rc.1 origin/main && git push origin v0.1.0-rc.1
gh run watch
```

Expect half an hour to an hour, most of it the two builds and Apple's two answers. Apple can take longer the first time. In the end there is a draft `v0.1.0-rc.1` with `DataWicket-0.1.0-rc.1.dmg`, the Homebrew cask `datawicket.rb`, and the titles of the merged pull requests as notes.

When a step fails, "Re-run failed jobs" is safe. If only the draft failed, delete a half-made one first.

Leave a trial as a draft. To undo it:

```sh
gh release delete v0.1.0-rc.1 --yes
git push origin --delete v0.1.0-rc.1 && git tag --delete v0.1.0-rc.1
```

Apple keeps its record that the build was notarized. That cannot be undone and does no harm. Use the next number for another trial, not the same tag again.

## Trying it

The app must not touch your own data, so do this in a macOS account made for it (System Settings, Users & Groups), and delete that account afterwards. It has its own Keychain and its own agents, so install Claude Code there for the steps that need an agent. The Applications folder is shared with your account: do not open the app there while you try it, and delete it in the end. A Mac that has never seen DataWicket is better still, and step 1 needs one to count fully.

Make two trials first, `rc.1` and `rc.2`, with at least one merged change between them. Download both disk images and the `datawicket.rb` of rc.1 with a browser, and put them in `/Users/Shared`. The steps with an agent need the Agents page and the approvals (T25 and T26) in the build.

| | Do | You should see |
|---|---|---|
| 1 | Turn off Wi-Fi. Open the disk image of rc.1, drag DataWicket to Applications, open it | macOS asks once whether to open an app from the internet and says that Apple found no malicious software. Then the window opens. Not "could not verify", and no question about the Keychain |
| 2 | Turn on Wi-Fi. Open About DataWicket | The version, and our and the others' licences. "Source code of this version" opens the commit that the trial was built from |
| 3 | Add a Postgres connection with a password and a MongoDB connection. Open both. Quit, open the app again, open both again | No question about the Keychain, and no question for the password |
| 4 | Run `[1, 2].map(n => n * 2)` and a `find` in the MongoDB playground | Both results. This is the first time that the app runs the sandboxed program |
| 5 | In Terminal, run `/Applications/DataWicket.app/Contents/MacOS/datawicket-mcp --install claude`. Start the agent again, ask it to list its databases, and allow it in the app | It shows the path that it writes, which is the one in Applications. The app asks once about this agent, and then the agent lists the connections |
| 6 | Quit the app and the agent. Start only the agent, and ask it again | The app starts in the background and the agent gets its answer |
| 7 | Only after step 5 worked, or a refusal here says nothing. Copy the bridge and sign the copy as nobody: `cp /Applications/DataWicket.app/Contents/MacOS/datawicket-mcp ~/other && codesign --force --sign - --identifier datawicket-mcp ~/other`. Give the agent `~/other` as its server and start it again. Afterwards give it back the one of step 5 | The agent gets no databases, and the app does not ask about it. A bridge of a real other team needs a second certificate. It fails the same check |
| 8 | Quit the app. Replace it with rc.2 from the other disk image, and open it | No question about the Keychain. Both connections open without a password |
| 9 | Ask the agent from step 5 again, without changing anything | An answer, without a new question about the agent |
| 10 | Run the script from step 4 again | The same results |
| 11 | On an Intel Mac, repeat steps 1 to 4 with rc.1, then 8 and 10 with rc.2. Without one, choose "Open using Rosetta" in the app's Get Info window, again after replacing the app | The same. Activity Monitor shows Intel as the kind of both DataWicket and `datawicket-script` |
| 12 | Quit. Copy the app to your home folder, delete `Contents/MacOS/datawicket-script` in the copy, open the copy and run the script | Either macOS refuses the changed app, or the script ends with "the program that runs scripts is missing". Never a result |
| 13 | Copy the app again and take away the sandbox: `codesign --force --options runtime --sign - <copy>/Contents/MacOS/datawicket-script`. Open the copy and run the script | Either macOS refuses the changed app, or the script ends with "not in its sandbox". Never a result |

In steps 12 and 13 macOS may stop the copy, or ask whether it may use the Keychain. Deny that. Either way nothing ran, but it was macOS that refused, and the app's own check was not reached. In `crates/js/src/hostile`, the tests `a_program_that_cannot_start_is_told_from_one_that_is_missing` and `a_release_runs_nothing_in_a_program_without_the_sandbox` show that check.

To try the cask before anything is published, point it at the disk image and install it from a tap that exists only on this Mac. First delete DataWicket from Applications, because Homebrew does not replace an app that it did not install. This needs the account that Homebrew belongs to, and does not open the app:

```sh
brew tap-new --no-git local/trial
mkdir -p "$(brew --repository local/trial)/Casks"
sed 's|^  url .*|  url "file:///Users/Shared/DataWicket-0.1.0-rc.1.dmg"|' /Users/Shared/datawicket.rb >"$(brew --repository local/trial)/Casks/datawicket.rb"
brew install --cask local/trial/datawicket
readlink "$(which datawicket-mcp)"
```

The last line shows the program inside the app in Applications. `datawicket-mcp --install claude` writes that path too, and not the link. Then `brew uninstall --cask datawicket` and `brew untap local/trial`.

## The release

1. Push the tag `v0.1.0` in the same way, and try the draft at least with steps 1 to 4.
2. Read the notes and publish the draft. Older versions show "Version 0.1.0 is out" at the bottom of the sidebar. They ask when their window comes to the front, if the last time was more than a day ago.
3. Put `datawicket.rb` where people install it from. There is no tap yet.

A published release that turns out bad is not taken back but followed by the next version.

## Script runner identity

Local builds use the `.script-development` sandbox. The signing workflow builds both architectures with `DATAWICKET_SIGNED_RELEASE=1` for the separate `.script-runner` sandbox. The old `.script` container is left alone. The helper needs no data from earlier runs.

For the upgrade check, run a playground expression twice after installing the signed build on a Mac that has run a local build. Neither run should ask for access to an earlier version’s data. Repeat after updating to the next signed build.

## On your own Mac

`cargo run -p datawicket` is enough to work on the app. To look at the bundle, without a certificate (each build starts from nothing and takes several minutes):

```sh
packaging/build.sh arm64 target/programs
packaging/bundle.sh - target target/programs
packaging/check.sh trial target/DataWicket.app
```

**Do not open that app in your own account.** It is a release build, so it uses your real Keychain, and its signature belongs to nobody.

`third-party-licences.txt` is made by `packaging/licences.sh`. It takes them from the packages in Cargo's cache, also for code that a package copied from others. What is only in the head of a C file is in `licenses/`. Run it after changing a dependency, `NOTICE` or `licenses/`. CI fails when it is out of date.
