# -*- mode: python ; coding: utf-8 -*-
import os
from PyInstaller.utils.hooks import collect_data_files
from PyInstaller.utils.hooks import collect_all

datas = []
binaries = []
hiddenimports = ['transcribe_file', 'transcribe_groq', 'transcribe_gigaam', 'translate', 'subtitles', 'diarize_whisper', 'diarize_gigaam', 'transcribe_cpp']
datas += collect_data_files('faster_whisper')
# cudnn64_9.dll ships inside the ctranslate2 wheel (0.3 MB) and is required for
# GPU inference. It must stay in the core — the CUDA addon wheels don't contain it.
import ctranslate2
datas += [(os.path.join(os.path.dirname(ctranslate2.__file__), 'cudnn64_9.dll'), 'ctranslate2')]


a = Analysis(
    ['engine.py'],
    pathex=[],
    binaries=binaries,
    datas=datas,
    hiddenimports=hiddenimports,
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=[],
    noarchive=False,
    optimize=0,
)
pyz = PYZ(a.pure)

exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name='OpenTranscribe-engine',
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=True,
    console=True,
    disable_windowed_traceback=False,
    argv_emulation=False,
    target_arch=None,
    codesign_identity=None,
    entitlements_file=None,
)
coll = COLLECT(
    exe,
    a.binaries,
    a.datas,
    strip=False,
    upx=True,
    upx_exclude=[],
    name='OpenTranscribe-engine',
)
