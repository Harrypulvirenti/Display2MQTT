# Preparing a Windows release

## Public repository checks

- Keep private vulnerability reporting enabled. Verify that contributors can use **Report a vulnerability** as described in [SECURITY.md](../SECURITY.md).
- Review the files and commit identities before pushing. Use GitHub noreply addresses.
  Run `python3 scripts/public_tree.py` on a fresh source export as well as the checkout.
  Review pictures visually and inspect new file formats by hand. Pattern checks cannot identify all private data.
- Verify the packaged Microsoft terms against the approved file and review the [Inno Setup licence](https://github.com/jrsoftware/issrc/blob/is-7_1_1/license.txt).
  Confirm the actual tool versions and notices. No workflow accepts terms on the maintainer's behalf.
- Keep fork workflows read-only. Check [Actions permissions](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax)
  and availability of [artifact attestations](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations).
  The workflows use GitHub's automatic token and OIDC. No repository secret is required.

## Get the tested installer for the PC check

After a push to `develop`, download `candidate-<attempt>` from the successful
CI run for that commit. Confirm **overall** passed. An installer upload alone
does not establish that the other checks passed. The artifact contains
the tested installer, portable ZIP and `SHA256SUMS`. This push creates no draft.
CI keeps the candidate for 14 days on these pushes and on manual **Prepare draft** runs.

## Prepare and inspect the draft

1. Select the reviewed ref in **Prepare draft** and run it manually. The workflow
   must be on the default branch. The version comes from Cargo. Reserve a fresh
   `vX.Y.Z` tag and check for an existing draft before dispatch.
2. The [local CI call](https://docs.github.com/en/actions/how-tos/reuse-automations/reuse-workflows)
   always runs the full Linux, macOS, Windows, Home Assistant and cargo-deny
   checks. Only a successful **overall** job exposes the tested candidate ID
   to the attestation and draft jobs. Windows builds the three
   static-CRT programs once. Verified records, notices and repository files
   feed the ZIP. A second hosted Windows job downloads it by artifact ID and checks
   [Inno 7.1.1 x64](https://github.com/jrsoftware/issrc/releases/tag/is-7_1_1)
   against its [asset SHA-256](https://jrsoftware.org/inno-setup/downloads) before execution.
   It compiles both installers and runs the [hosted subset](development.md#installer-build-and-windows-job).
   The older fixture uses identical programs with a 0.0.0 marker. It proves no
   compatibility with previous binaries. Only the ZIP, candidate setup and their
   combined SHA256SUMS enter the candidate artifact.
3. Two separate jobs download that same artifact by ID and verify the checksums.
   Only the [attestation job](https://github.com/actions/attest) can request an
   OIDC token and write provenance for the ZIP and installer. Only the draft job can
   write contents. It refuses an existing tag and uses
   [gh release create --draft](https://cli.github.com/manual/gh_release_create)
   targeting the run SHA. Inspect any partial draft after a failed upload.
4. Check the target commit, tag and three assets. `SHA256SUMS` lists the ZIP
   and installer and has no attestation of its own. Compare both hashes and run
   `gh attestation verify FILE --repo OWNER/REPO` once for the ZIP and once
   for the installer. Check the source revision and workflow. Provenance does
   not sign Windows executables.
   Complete the [real PC checks](hardware-validation.md#installer--pending-windows-validation),
   review the notices and replace the notes placeholder. Only the maintainer publishes.

After the first public release, prepare a separate WinGet submission using the
published installer URL, SHA-256, user scope and [Inno switches](development.md#installer-build-and-windows-job).

## Microsoft runtime

The maintainer approved [the Microsoft runtime terms](../packaging/MICROSOFT-TERMS.txt).
Keep this file as the sole source. Check its bytes in the ZIP and installed folder
and its entry in the ZIP's `SHA256SUMS`. Display2MQTT's own code remains MIT licensed.

Each interactive run uses Inno Setup's [licence page](https://jrsoftware.org/inno-setup/documentation/topic_wizardpages.htm)
once, including updates and repairs. Setup requires acceptance to continue.
[Silent modes](https://jrsoftware.org/inno-setup/documentation/topic_setupcmdline.htm)
hide the wizard and show no acceptance prompt. The hosted test uses `/VERYSILENT`
and removes the terms from the older installation before upgrading to model
the previous file set. Check the interactive page separately on Windows.

The programs link parts of the static Visual C++ runtime and the Windows SDK's static
Universal CRT ([runtime table](https://learn.microsoft.com/en-us/cpp/c-runtime-library/crt-library-features)).
The [builder](https://github.com/actions/runner-images/blob/main/images/windows/Windows2022-Readme.md)
has Visual Studio Enterprise 2022. Its [terms](https://visualstudio.microsoft.com/license-terms/vs2022-ga-proenterprise/),
section 5, *Distributable Code*, read on 2026-12-29, require the distributor to

> add significant primary functionality to it in your applications;

> require distributors and external end users to agree to terms that protect the Distributable Code at least as much as this agreement;

> indemnify, defend, and hold harmless Microsoft from any claims, including attorneys’ fees, related to the distribution or use of your applications, except to the extent that any claim is based solely on the Distributable Code.

They also exclude preview components, Microsoft trademarks in the program's name and
licences that would require the source of Microsoft's code. The
[SDK text](https://github.com/microsoft/win32metadata/blob/main/licenses/sdk_license.txt)
has similar requirements and allows `.lib` files only as the result of linking.

The [redistribution list](https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution)
names the runtime packages and does not mention the static libraries. No Microsoft page
was found that says plainly that they are covered. Read the terms again when the builder
changes. The approved text is a precaution. This summary is not legal advice.
