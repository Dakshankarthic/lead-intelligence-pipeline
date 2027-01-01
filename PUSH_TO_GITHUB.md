# Publish Module 3 on GitHub

This release is intended to be applied to the root of the existing `lead-intelligence-pipeline` clone. The procedure creates a separate branch and stages only the Module 3 contribution. It does not modify `main` or merge any other module branch.

## 1. Copy the downloaded ZIP to D:

The browser normally saves the downloaded file to your Downloads folder, not directly to D:. First confirm the file exists, then copy it to D:.

```powershell
$download = Join-Path $env:USERPROFILE 'Downloads\module-3-med-release-v2.zip'
$releaseOnD = 'D:\LeadEngine\module-3-med-release-v2.zip'

if (-not (Test-Path $download)) {
    throw "ZIP not found at $download. Check your browser's actual download location."
}
New-Item -ItemType Directory -Force -Path 'D:\LeadEngine' | Out-Null
Copy-Item -LiteralPath $download -Destination $releaseOnD -Force
Test-Path $releaseOnD
```

The last command should return `True`.

## 2. Confirm the repository and create the branch BEFORE extracting

```powershell
$repo = 'D:\LeadEngine\lead-intelligence-pipeline'
Set-Location $repo

git rev-parse --show-toplevel
git remote -v
git status --short
```

Confirm this is the expected repository and that `origin` points to `Dakshankarthic/lead-intelligence-pipeline`. Stop if `git status --short` shows unrelated work that has not been backed up or understood.

Create the feature branch from the latest `main`:

```powershell
git fetch origin
git switch -c module-3-med origin/main
```

If the local branch already exists, inspect it and use `git switch module-3-med` only if it is the intended branch. Do not reset or force-push a shared branch.

## 3. Extract the release into the repository root

```powershell
Expand-Archive -LiteralPath 'D:\LeadEngine\module-3-med-release-v2.zip' -DestinationPath $repo -Force
```

This places `m3_hybrid_rag` directly under the repository root; it must not create an extra nested `m3_hybrid_rag\m3_hybrid_rag` folder. The archive does not contain `.env`, `.venv`, databases, Chroma indexes or local uploads, so those local files are not replaced.

## 4. Stage only the intended Module 3 contribution

```powershell
git add .gitignore README.md AGENTS.md PUSH_TO_GITHUB.md .github/workflows/module3-tests.yml m3_hybrid_rag
```

Do **not** use `git add .` or `git add -A` for this publication.

Review the staged paths:

```powershell
git status --short
git diff --cached --name-only
git diff --cached --check
```

The staged paths should be limited to the root README/security ignore/AI guidance, the Module 3 workflow and handoff file, and `m3_hybrid_rag/` source/docs/tests/scripts. `.env.example` is allowed; `.env` is not.

Run this guard to identify prohibited staged files. It should return no output:

```powershell
git diff --cached --name-only | Select-String -Pattern '(^|/)\.env($|/)|(^|/)\.venv(/|$)|__pycache__|\.pytest_cache|(^|/)data(/|$)|(^|/)chroma(/|$)|\.((db)|(sqlite)|(sqlite3)|(pyc)|(pyo)|(log))$'
```

Then review the staged changes and check for accidental credentials:

```powershell
git diff --cached --stat
git diff --cached
```

## 5. Commit and push

```powershell
git commit -m "feat(m3): add hybrid retrieval and context engine"
git push -u origin module-3-med
```

After the push, open:

`https://github.com/Dakshankarthic/lead-intelligence-pipeline/tree/module-3-med`

The branch should show the new root README, `AGENTS.md`, `m3_hybrid_rag/`, the test workflow and the existing M1/contracts files inherited from `main`.

## 6. Share the handoff

Ask each module teammate to start with:

1. `m3_hybrid_rag/README.md`
2. `m3_hybrid_rag/docs/WINDOWS_D_DRIVE_SETUP.md`
3. `m3_hybrid_rag/docs/TEAM_HANDOFF.md`
4. `m3_hybrid_rag/docs/API_REFERENCE.md`
5. `m3_hybrid_rag/docs/AI_HANDOFF_PROMPT.md`

The branch is for review. Do not merge into `main` until the team has reviewed the API/contract boundaries and integration acceptance checklist.
