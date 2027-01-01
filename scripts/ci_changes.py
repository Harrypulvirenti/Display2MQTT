"""Only ordinary edits to reviewed prose can skip the build."""
import os
import subprocess

PROSE = {b"CONTRIBUTING.md", b"SECURITY.md", b"docs/architecture.md",
         b"docs/development.md", b"docs/releasing.md", b"docs/performance.md"}


def prose_only(diff):
    fields = diff.split(b"\0")
    return (len(fields) >= 3 and len(fields) % 2 == 1 and not fields[-1]
            and all(status == b"M" and path in PROSE
                    for status, path in zip(fields[::2], fields[1::2])))


def light(event, ref, base):
    branch = (event == "push" and ref.startswith("refs/heads/")
              and ref not in ("refs/heads/develop", "refs/heads/main"))
    if not branch and not (event == "pull_request" and base == "develop"):
        return False
    # The preceding push might have been cancelled before testing its code.
    try:
        return prose_only(subprocess.check_output([
            "git", "diff", "--name-status", "-z", "--no-renames",
            "refs/remotes/origin/develop...HEAD", "--"]))
    except subprocess.CalledProcessError:
        return False


if __name__ == "__main__":
    result = light(os.environ["GITHUB_EVENT_NAME"], os.environ["GITHUB_REF"],
                   os.environ.get("GITHUB_BASE_REF"))
    print("light=" + str(result).lower())
