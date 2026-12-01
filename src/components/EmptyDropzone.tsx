import { AlertCircle, FolderOpen, Loader2, Upload } from 'lucide-react'
import { isTauriRuntime } from '../api/backend'
import appIcon from '../assets/app-icon.svg'
import { useI18n } from '../lib/i18n'

export interface EmptyDropzoneProps {
  isDragging: boolean
  isLoading: boolean
  errorMessage: string | null
  onOpenFile: () => void
}

export function EmptyDropzone({
  isDragging,
  isLoading,
  errorMessage,
  onOpenFile,
}: EmptyDropzoneProps) {
  const { locale, t } = useI18n()
  const isDesktop = isTauriRuntime()

  return (
    <section
      className={`empty-stage ${isDragging ? 'is-dragging' : ''} ${isLoading ? 'is-loading' : ''}`}
      aria-label={t.emptyRegionAria}
    >
      <div className="empty-card">
        <div
          className={`empty-icon ${!isLoading && !isDragging ? 'empty-icon--brand' : ''}`}
          aria-hidden="true"
        >
          {isLoading ? (
            <Loader2 size={26} strokeWidth={1.75} className="is-spinning" />
          ) : isDragging ? (
            <Upload size={26} strokeWidth={1.75} />
          ) : (
            <img
              src={appIcon}
              alt=""
              className="empty-brand-icon"
              width={56}
              height={56}
              draggable={false}
            />
          )}
        </div>

        <h1 className="empty-title">
          {isLoading
            ? t.emptyLoadingTitle
            : isDragging
              ? t.emptyDragTitle
              : t.emptyDefaultTitle}
        </h1>

        <p className="empty-formats">
          {isDesktop
            ? 'WAV, FLAC, MP3, OGG, M4A, AAC · MP4, MOV, MKV, WebM, AVI'
            : locale === 'ru'
              ? 'WAV, FLAC, MP3, OGG, M4A, AAC, Opus · Rust WebAssembly (локально в браузере)'
              : 'WAV, FLAC, MP3, OGG, M4A, AAC, Opus · Rust WebAssembly (runs locally in browser)'}
        </p>

        <button
          type="button"
          className="btn btn--primary empty-cta"
          onClick={onOpenFile}
          disabled={isLoading}
        >
          <FolderOpen size={15} strokeWidth={1.85} aria-hidden="true" />
          <span>{isLoading ? t.emptyLoadingBtn : t.emptyChooseBtn}</span>
        </button>

        {errorMessage && (
          <div className="empty-error" role="alert">
            <AlertCircle size={15} strokeWidth={1.85} aria-hidden="true" />
            <span>{errorMessage}</span>
          </div>
        )}

        <dl className="empty-specs">
          <div className="empty-spec-item">
            <dt>{t.emptySpec1Title}</dt>
            <dd>{t.emptySpec1Desc}</dd>
          </div>
          <div className="empty-spec-item">
            <dt>{t.emptySpec2Title}</dt>
            <dd>{t.emptySpec2Desc}</dd>
          </div>
          <div className="empty-spec-item">
            <dt>{t.emptySpec3Title}</dt>
            <dd>{t.emptySpec3Desc}</dd>
          </div>
        </dl>

        <p className={`empty-credit ${!isDesktop ? 'empty-credit--web' : ''}`}>
          {isDesktop ? (
            'Made by Aviello Studio'
          ) : (
            <>
              {locale === 'ru'
                ? 'Веб-версия запускает реальный Rust DSP-движок SeamForge локально в браузере — файлы никуда не загружаются. '
                : 'This web build runs the real SeamForge Rust DSP engine locally in your browser — files never leave your device. '}
              <a
                className="empty-credit-link"
                href="https://github.com/Aviello-Studio/seamforge"
                target="_blank"
                rel="noopener noreferrer"
              >
                {locale === 'ru' ? 'Полная desktop-версия и исходный код на GitHub' : 'Full desktop app & source on GitHub'}
              </a>
            </>
          )}
        </p>
      </div>
    </section>
  )
}
