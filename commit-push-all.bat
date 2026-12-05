@echo off
setlocal EnableExtensions
title Fonix - Commit and Push All

rem ============================================================
rem  commit-push-all.bat
rem  Stage ALL changes (git add -A, respects .gitignore),
rem  commit them, then push the current branch to origin.
rem
rem  Usage:
rem    commit-push-all.bat [commit message] [--yes] [--no-push] [--no-pause]
rem
rem    commit-push-all.bat                  prompt for a message, ask to confirm
rem    commit-push-all.bat "fix login bug"  use this message, still confirm
rem    commit-push-all.bat "wip" --yes --no-pause
rem                                            fully automatic (Task Scheduler / CI)
rem    commit-push-all.bat "wip" --no-push    commit only, do not push
rem
rem  With no message you are prompted; pressing Enter uses an
rem  automatic message with the current date and time.
rem  Double-clicking runs interactively and pauses at the end.
rem ============================================================

cd /d "%~dp0"

set "MSG="
set "ASSUME_YES=0"
set "NO_PUSH=0"
set "NO_PAUSE=0"
set "EXITCODE=0"
set "BRANCH="

rem ---- parse arguments: non-flag words together form the message ----
:parse_args
if "%~1"=="" goto args_done
if /i "%~1"=="--yes" goto arg_yes
if /i "%~1"=="--no-push" goto arg_nopush
if /i "%~1"=="--no-pause" goto arg_nopause
if "%MSG%"=="" (set "MSG=%~1") else (set "MSG=%MSG% %~1")
shift
goto parse_args

:arg_yes
set "ASSUME_YES=1"
shift
goto parse_args

:arg_nopush
set "NO_PUSH=1"
shift
goto parse_args

:arg_nopause
set "NO_PAUSE=1"
shift
goto parse_args

:args_done

rem ---- pre-flight checks ----
where git >nul 2>nul
if errorlevel 1 goto no_git

git rev-parse --is-inside-work-tree >nul 2>nul
if errorlevel 1 goto not_a_repo

rem symbolic-ref also works before the first commit (unborn branch)
for /f "delims=" %%B in ('git symbolic-ref --short -q HEAD 2^>nul') do set "BRANCH=%%B"
if "%BRANCH%"=="" goto detached_head

git remote get-url origin >nul 2>nul
if errorlevel 1 goto no_origin

rem ---- count pending changes (modified, deleted, new, renamed) ----
set /a COUNT=0
for /f "delims=" %%L in ('git status --porcelain') do set /a COUNT+=1

echo.
echo ============================================
echo  FONIX - COMMIT AND PUSH ALL
echo ============================================
echo  Branch : %BRANCH%
echo  Remote : origin
echo  Pending: %COUNT% file(s)
echo ============================================
echo.

if "%COUNT%"=="0" goto nothing_pending

echo Changes to be committed:
git -c core.quotepath=false status --short
echo.

rem ---- commit message: argument, prompt, or automatic ----
if not "%MSG%"=="" goto have_msg
set /p MSG=Enter commit message (press Enter for automatic message):
if not "%MSG%"=="" goto have_msg
for /f "delims=" %%D in ('powershell -NoProfile -Command "Get-Date -Format yyyy-MM-dd_HH-mm" 2^>nul') do set "MSG=chore: auto commit %%D"
if "%MSG%"=="" set "MSG=chore: auto commit %DATE% %TIME%"
:have_msg

rem ---- confirmation (skipped with --yes) ----
if "%ASSUME_YES%"=="1" goto confirmed
set "CONFIRM="
set /p CONFIRM=Stage, commit and push %COUNT% file(s) to origin/%BRANCH%? [y/N]:
if /i "%CONFIRM%"=="y" goto confirmed
if /i "%CONFIRM%"=="yes" goto confirmed
echo Aborted. Nothing was committed or pushed.
set "EXITCODE=2"
goto finish

:confirmed
echo.
echo [1/3] Staging all changes...
git add -A
if errorlevel 1 goto add_failed

git diff --cached --quiet
if not errorlevel 1 goto nothing_staged

echo [2/3] Committing: %MSG%
git commit -m "%MSG%"
if errorlevel 1 goto commit_failed
goto do_push

:nothing_staged
echo [INFO] Nothing staged after git add -A (ignored files only?). Skipping commit.
goto do_push

:nothing_pending
echo Working tree is clean - nothing to commit.
echo (Any unpushed commits will still be pushed below.)
goto do_push

rem ---- pull (rebase) if an upstream exists, then push ----
:do_push
if "%NO_PUSH%"=="1" goto no_push_done

echo.
echo [3/3] Pushing to origin/%BRANCH%...
git rev-parse --abbrev-ref --symbolic-full-name "@{upstream}" >nul 2>nul
if errorlevel 1 goto push_direct

git pull --rebase origin "%BRANCH%"
if errorlevel 1 goto rebase_failed

git push -u origin "%BRANCH%"
if errorlevel 1 goto push_failed
goto push_ok

:push_direct
git push -u origin "%BRANCH%"
if errorlevel 1 goto push_failed

:push_ok
echo.
echo [OK] Done. Branch %BRANCH% is up to date on origin.
goto finish

:no_push_done
echo.
echo [OK] Committed locally. Push skipped (--no-push).
goto finish

rem ---- error paths ----
:no_git
echo [ERROR] Git is not installed or not in PATH. Install Git for Windows and retry.
set "EXITCODE=1"
goto finish

:not_a_repo
echo [ERROR] This folder is not inside a Git repository.
set "EXITCODE=1"
goto finish

:detached_head
echo [ERROR] Detached HEAD - check out a branch first (git switch ^<branch^>^), then retry.
set "EXITCODE=1"
goto finish

:no_origin
echo [ERROR] Remote "origin" is not configured for this repository.
set "EXITCODE=1"
goto finish

:add_failed
echo.
echo [ERROR] git add failed. See the message above.
set "EXITCODE=1"
goto finish

:commit_failed
echo.
echo [ERROR] git commit failed. See the message above.
echo         Tip: check for leftover merge/rebase state with: git status
set "EXITCODE=1"
goto finish

:rebase_failed
git rebase --abort >nul 2>nul
echo.
echo [ERROR] git pull --rebase failed - usually a conflict with remote changes.
echo         The rebase was aborted; your local commit is safe.
echo         Resolve manually with: git pull --rebase origin %BRANCH%
set "EXITCODE=1"
goto finish

:push_failed
echo.
echo [ERROR] git push failed. See the message above.
echo         Common causes: no network, authentication, or non-fast-forward.
set "EXITCODE=1"
goto finish

:finish
echo.
if "%NO_PAUSE%"=="0" pause
endlocal & exit /b %EXITCODE%
