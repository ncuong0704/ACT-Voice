# AI Voice Editor Windows Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement the tasks.

**Goal:** Deliver a Windows desktop app that creates a local project, clones an approved Vietnamese reference voice through a separate OmniVoice API, and saves and plays each generated WAV version.

**Architecture:** Tauri runs the React/TypeScript interface and Rust commands. Rust owns SQLite, project files, Windows credentials, and the HTTPS API client. FastAPI exposes asynchronous jobs and one inference worker with short-lived audio files. Each subsystem can be tested independently using the same HTTP contract.

**Tech stack:** Tauri 2, React, TypeScript, Rust, SQLite, FastAPI, OmniVoice 0.2.1, PyTorch 2.8 CUDA 12.6.

**Spec:** Approved Windows-first design and the two supplied reference documents. Voice cloning is the first release. Multi-track timeline, MP3 export, and macOS packaging follow independently.

## Global constraints

- Keep project data and generated audio on the desktop. Send only text, transcript, and the selected reference WAV for an inference job.
- Use a separate project directory. Keep the RAG chatbot workspace and production services isolated.
- Use one GPU job at a time and authenticated requests. Desktop credentials belong in the operating-system credential store.
- Preserve the source audio and every completed WAV. Resume jobs with a stable request ID across reconnects.
- Model inference must use the actual OmniVoice 0.2.1 interface. Keep offline contract tests separate from a real CUDA smoke test.

## Review focus

- Duplicate request after a lost network response.
- Closing and reopening a project with pending remote jobs.
- Rejecting missing credentials or invalid uploaded data.
- Preventing a failed result download from publishing a local audio version.
- Tracking the real clone benchmark independently of the installer build.

## 1. GPU API

- [x] Add failing HTTP lifecycle tests for authorization, job creation, idempotency, status and audio result.
- [x] Implement the FastAPI application, persistent queue, result retention and OmniVoice adapter in api/.
- [x] Run tests with a fake inference adapter. Provide an isolated one-GPU container configuration and deployment settings.

## 2. Desktop native

- [x] Add tests for local project persistence and idempotent job recovery.
- [x] Implement Tauri/Rust commands, SQLite, credential storage, native dialogs and API calls in desktop/src-tauri/.
- [x] Run Rust tests and build the Windows debug installer. Endpoint protection blocked the optimized dependency build script.

## 3. Desktop interface and integration

- [x] Add tests for connection, generation status and WAV version presentation.
- [x] Implement the React editor in desktop/ with local project actions, WAV onboarding, generation polling, and playback.
- [x] Run UI tests and production compilation.
- [x] Check actual HTTP schema compatibility and document installation and service startup in README.md.
- [x] Verify on an available GPU if isolated, licensed test execution is possible within the deployment scope. Report what the hardware test covers.
