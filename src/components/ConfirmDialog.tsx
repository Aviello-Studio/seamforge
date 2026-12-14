import { useEffect, useEffectEvent, useRef } from 'react'
import { AlertTriangle, X } from 'lucide-react'
import { useModalFocusTrap } from '../lib/dom'
import { useI18n } from '../lib/i18n'

export interface ConfirmDialogProps {
  title: string
  description: string
  detail?: string
  confirmLabel: string
  cancelLabel?: string
  danger?: boolean
  onConfirm: () => void
  onCancel: () => void
}

export function ConfirmDialog({
  title,
  description,
  detail,
  confirmLabel,
  cancelLabel,
  danger = false,
  onConfirm,
  onCancel,
}: ConfirmDialogProps) {
  const { t } = useI18n()
  const dialogRef = useRef<HTMLElement | null>(null)
  const cancelButtonRef = useRef<HTMLButtonElement | null>(null)
  const confirmButtonRef = useRef<HTMLButtonElement | null>(null)
  const resolvedCancelLabel = cancelLabel ?? t.confirmCancelDefault

  useModalFocusTrap(dialogRef, {
    initialFocusRef: danger ? cancelButtonRef : confirmButtonRef,
  })

  const onKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (event.code === 'Escape') {
      event.preventDefault()
      event.stopPropagation()
      onCancel()
    } else if (event.code === 'Enter') {
      const active = document.activeElement
      if (active && active.tagName === 'BUTTON' && active !== confirmButtonRef.current) return
      event.preventDefault()
      if (!event.repeat) {
        onConfirm()
      }
    }
  })

  useEffect(() => {
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])

  return (
    <div
      className="modal-backdrop modal-backdrop--confirm"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onCancel()
      }}
    >
      <section
        ref={dialogRef}
        className="confirm-modal"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="confirm-dialog-title"
        aria-describedby="confirm-dialog-desc"
        tabIndex={-1}
      >
        <header className="confirm-header">
          <div className="confirm-header-info">
            <span className={`confirm-icon ${danger ? 'is-danger' : ''}`} aria-hidden="true">
              <AlertTriangle size={16} strokeWidth={1.85} />
            </span>
            <h2 id="confirm-dialog-title">{title}</h2>
          </div>
          <button
            type="button"
            className="btn btn--ghost btn--icon"
            onClick={onCancel}
            aria-label={t.confirmCloseAria}
          >
            <X size={15} strokeWidth={1.85} aria-hidden="true" />
          </button>
        </header>

        <div className="confirm-body">
          <p id="confirm-dialog-desc" className="confirm-desc">
            {description}
          </p>
          {detail && <div className="confirm-detail">{detail}</div>}
        </div>

        <footer className="confirm-footer">
          <button ref={cancelButtonRef} type="button" className="btn" onClick={onCancel}>
            {resolvedCancelLabel}
          </button>
          <button
            ref={confirmButtonRef}
            type="button"
            className={`btn ${danger ? 'btn--danger' : 'btn--primary'}`}
            onClick={onConfirm}
          >
            {confirmLabel}
          </button>
        </footer>
      </section>
    </div>
  )
}
