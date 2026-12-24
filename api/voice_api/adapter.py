from pathlib import Path

from .speech_controls import parse_controls


MODEL = "k2-fsa/OmniVoice"
MODEL_REVISION = "3fc979d1cd72492cd679c5ac2611e0d7ac047ba1"


def load_omnivoice():
    import numpy as np
    import soundfile as sf
    import torch
    from huggingface_hub import snapshot_download
    from omnivoice import OmniVoice, OmniVoiceGenerationConfig

    if not torch.cuda.is_available():
        raise RuntimeError("OmniVoice requires an available CUDA GPU.")

    snapshot = Path(snapshot_download(repo_id=MODEL, revision=MODEL_REVISION))
    # The release resolves Hub names independently, so pass the pinned local snapshot.
    model = OmniVoice.from_pretrained(str(snapshot), device_map="cuda:0", dtype=torch.float16, load_asr=False)

    def generate(text, ref_text, reference, result, *, options=None):
        config = dict(options or {})
        prompt = {key: config.pop(key) for key in ("language", "instruct", "speed", "duration") if key in config}
        segments = parse_controls(text, fixed_duration="duration" in prompt)
        single = not segments or (len(segments) == 1 and not isinstance(segments[0], int) and segments[0].pace == 1)
        if not single:
            config["pad_duration"] = 0.0
        if config:
            prompt["generation_config"] = OmniVoiceGenerationConfig(**config)

        def speak(words, **kwargs):
            audio = model.generate(text=words, **kwargs)[0]
            if audio.ndim != 1 or audio.size == 0 or not np.isfinite(audio).all():
                raise RuntimeError("OmniVoice returned invalid audio.")
            return audio

        if reference is None:
            audio = speak(segments[0].text if segments else text, **prompt)
        elif single:
            audio = speak(segments[0].text if segments else text, ref_text=ref_text, ref_audio=str(reference), **prompt)
        else:
            voice = model.create_voice_clone_prompt(ref_audio=str(reference), ref_text=ref_text,
                                                    preprocess_prompt=config.get("preprocess_prompt", True))
            rate = prompt.pop("speed", 1.0)
            parts = []
            for segment in segments:
                if isinstance(segment, int):
                    parts.append(np.zeros(round(model.sampling_rate * segment / 1000), dtype=np.float32))
                else:
                    part = speak(segment.text, voice_clone_prompt=voice, speed=rate * segment.pace, **prompt)
                    parts.append(np.clip(part * 1.25, -1.0, 1.0) if segment.emphasize else part)
            audio = np.concatenate(parts)
        sf.write(result, audio, model.sampling_rate, subtype="PCM_16", format="WAV")

    return generate
