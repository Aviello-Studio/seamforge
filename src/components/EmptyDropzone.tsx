import { AlertCircle, ArrowRight, FolderOpen, Loader2, Upload } from 'lucide-react'
import { SUPPORTED_MEDIA_HINT } from '../api/backend'
import appIcon from '../assets/app-icon.svg'
import { isMacPlatform } from '../lib/dom'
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
  const { t } = useI18n()
  const openShortcut = isMacPlatform() ? 'Cmd+O' : 'Ctrl+O'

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
            <Loader2 size={24} strokeWidth={1.75} className="is-spinning" />
          ) : isDragging ? (
            <Upload size={24} strokeWidth={1.75} />
          ) : (
            <img
              src={appIcon}
              alt=""
              className="empty-brand-icon"
              width={52}
              height={52}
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

        <p className="empty-formats">{SUPPORTED_MEDIA_HINT}</p>

        <button
          type="button"
          className="btn btn--primary empty-cta"
          onClick={onOpenFile}
          disabled={isLoading}
        >
          <FolderOpen size={15} strokeWidth={1.85} aria-hidden="true" />
          <span>{isLoading ? t.emptyLoadingBtn : t.emptyChooseBtn}</span>
          {!isLoading && <kbd className="kbd">{openShortcut}</kbd>}
        </button>

        {errorMessage && (
          <div className="empty-error" role="alert">
            <AlertCircle size={15} strokeWidth={1.85} aria-hidden="true" />
            <span>{errorMessage}</span>
          </div>
        )}

        <ol className="empty-workflow">
          <li className="empty-workflow-step">
            <span>{t.emptyStep1}</span>
            <ArrowRight size={12} strokeWidth={1.85} className="empty-workflow-arrow" aria-hidden="true" />
          </li>
          <li className="empty-workflow-step">
            <span>{t.emptyStep2}</span>
            <ArrowRight size={12} strokeWidth={1.85} className="empty-workflow-arrow" aria-hidden="true" />
          </li>
          <li className="empty-workflow-step">
            <span>{t.emptyStep3}</span>
          </li>
        </ol>

        <p className="empty-credit">Aviello Studio</p>
      </div>
    </section>
  )
}
