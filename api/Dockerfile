FROM python:3.12-slim-bookworm

ENV PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    OMNIVOICE_DATA_DIR=/data \
    HF_HOME=/models

WORKDIR /app
RUN apt-get update \
    && apt-get install -y --no-install-recommends libsndfile1 \
    && rm -rf /var/lib/apt/lists/*

COPY requirements.txt requirements-gpu.txt ./
RUN python -m pip install --no-cache-dir --index-url https://download.pytorch.org/whl/cu126 \
        torch==2.8.0+cu126 torchaudio==2.8.0+cu126 \
    && python -m pip install --no-cache-dir -r requirements.txt -r requirements-gpu.txt
ENV USE_HUB_KERNELS=NO

RUN groupadd --gid 10001 omnivoice \
    && useradd --create-home --uid 10001 --gid 10001 omnivoice \
    && mkdir -p /data /models \
    && chown omnivoice:omnivoice /data /models
COPY voice_api/ ./voice_api/
USER omnivoice

EXPOSE 8787
CMD ["python", "-m", "voice_api.app"]
