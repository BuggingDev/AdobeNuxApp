#!/bin/sh
# Lists the commits after COMMIT that change the program itself: tools/program-changes.sh COMMIT
# Documents, pictures of the README and tests do not count, as in NO_UPDATE of src/backend.rs.
set -eu
cd "$(dirname "$0")/.."
git cat-file -e "$1^{commit}"
git log --oneline --no-merges "$1..HEAD" -- . ':(exclude,glob)**/*.md' ':(exclude,glob)**/LICENSE*' ':(exclude)NOTICE' \
    ':(exclude)docs' ':(exclude)tests' ':(exclude)assets/readme' ':(exclude).github' ':(exclude).vscode' ':(exclude,glob)**/.git*'
