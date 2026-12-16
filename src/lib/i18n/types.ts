export type Locale = 'en' | 'ru' | 'zh' | 'ja' | 'ko' | 'hi' | 'es' | 'de'

export interface LocaleOption {
  code: Locale
  label: string
}

export const LOCALES: readonly LocaleOption[] = [
  { code: 'en', label: 'EN' },
  { code: 'ru', label: 'RU' },
  { code: 'zh', label: '中文' },
  { code: 'ja', label: '日本語' },
  { code: 'ko', label: '한국어' },
  { code: 'hi', label: 'हिन्दी' },
  { code: 'es', label: 'ES' },
  { code: 'de', label: 'DE' },
] as const

export interface TranslationMap {
  titlebarStudio: string
  titlebarBitDepth: string
  titlebarClear: string
  titlebarClearTitle: string
  titlebarOpen: string
  titlebarOpenTitle: string
  titlebarLangLabel: string
  titlebarWindowControls: string
  titlebarMinimize: string
  titlebarMaximize: string
  titlebarMaximizeAria: string
  titlebarRestore: string
  titlebarRestoreAria: string
  titlebarClose: string
  titlebarHelpAria: string
  titlebarHelpTitle: string

  helpDialogTitle: string
  helpDialogIntro: string
  helpDialogCloseAria: string
  helpDialogClose: string
  keySpace: string
  keyWheel: string
  keyShiftWheel: string
  helpRowPlay: string
  helpRowSeam: string
  helpRowMute: string
  helpRowCandidates: string
  helpRowOpen: string
  helpRowExport: string
  helpRowZoom: string
  helpRowPan: string

  emptyRegionAria: string
  emptyLoadingTitle: string
  emptyDragTitle: string
  emptyDefaultTitle: string
  emptyLoadingBtn: string
  emptyChooseBtn: string
  emptyStep1: string
  emptyStep2: string
  emptyStep3: string

  workspaceHeading: string
  waveformRegionAria: string
  waveformCanvasAria: string
  waveformZoomGroupAria: string
  waveformZoomOut: string
  waveformZoomCurrentAria: string
  waveformZoomIn: string
  waveformFitTrack: string
  waveformFitTrackTitle: string
  waveformToSeam: string
  waveformToSeamTitle: string
  waveformBeats: string
  waveformBeatsDisabledTitle: string
  waveformBeatsBeatlessTitle: string
  waveformBeatsToggleTitle: string
  waveformPanbarAria: string

  seamRegionAria: string
  seamTitle: string
  seamLegendAria: string
  seamLegendTail: string
  seamLegendHead: string
  seamLegendBlended: string
  seamMetricAlignment: string
  seamMetricSmoothness: string
  seamQualitySeamless: string
  seamQualityGood: string
  seamQualityRough: string
  seamFineTune: string
  seamFineTuneTitle: string
  seamVocalWarning: string
  seamScopeAria: string
  seamStart: string
  seamEnd: string
  seamNudgeStartAria: string
  seamNudgeEndAria: string
  seamSnapTitle: string
  seamSnapStartAria: string
  seamSnapEndAria: string
  seamCrossfade: string
  seamCurve: string
  seamCurveGroupAria: string
  seamCurveLinear: string
  seamCurveSmooth: string
  seamCurveConstantGainTitle: string
  seamCurveEqualPowerTitle: string
  unitMs: string

  sidebarRegionAria: string
  sidebarTitle: string
  sidebarModeLabel: string
  sidebarModeAria: string
  sidebarModeAuto: string
  sidebarModeAutoTitle: string
  sidebarModeRhythmic: string
  sidebarModeRhythmicTitle: string
  sidebarModeVocal: string
  sidebarModeVocalTitle: string
  sidebarModeAmbient: string
  sidebarModeAmbientTitle: string
  sidebarRegimeMetered: string
  sidebarRegimeMeteredTitle: string
  sidebarRegimeRubato: string
  sidebarRegimeRubatoTitle: string
  sidebarRegimeBeatless: string
  sidebarRegimeBeatlessTitle: string
  sidebarAnalyzingFallback: string
  sidebarProgressAria: string
  sidebarCancel: string
  sidebarFindSeams: string
  sidebarReanalyzeTitle: string
  sidebarMatchTitle: string
  sidebarEmptyAnalyzing: string
  sidebarEmptyIdle: string

  transportRegionAria: string
  transportPlay: string
  transportPause: string
  transportPlayTitle: string
  transportAudioUnavailable: string
  transportSeam: string
  transportSeamTitle: string
  transportLoopPositionAria: string
  transportPlaybackPositionAria: string
  transportVolumeRegionAria: string
  transportVolumeSliderAria: string
  transportVolumeSliderTitle: string
  transportMuteAria: string
  transportMuteTitle: string
  transportUnmuteAria: string
  transportUnmuteTitle: string
  transportExportModeAria: string
  transportExportModeTitle: string
  transportExportOptionsAria: string
  transportExportSectionMode: string
  transportExportSectionQuality: string
  transportExportModeLoopOnly: string
  transportExportModeLoopOnlyDesc: string
  transportExportModeTaggedWav: string
  transportExportModeTaggedWavShort: string
  transportExportModeTaggedWavDesc: string
  transportExportModeSplit: string
  transportExportModeSplitShort: string
  transportExportModeSplitDesc: string
  transportExportNoIntroHint: string
  transportExportIntroTag: string
  transportExportLoopTag: string
  transportWavFormatAria: string
  transportWav16Short: string
  transportWav16Hint: string
  transportWav24Short: string
  transportWav24Hint: string
  transportWav32Short: string
  transportWav32Hint: string
  transportExport: string
  transportExporting: string
  transportExportTitle: string

  trimTitle: string
  trimCanvasAria: string
  trimCloseAria: string
  trimCloseTitle: string
  trimStartLabel: string
  trimEndLabel: string
  trimDurationLabel: string
  trimVolumeAria: string
  trimPlay: string
  trimStop: string
  trimUseFull: string
  trimApply: string

  confirmCancelDefault: string
  confirmCloseAria: string
  confirmClearTitle: string
  confirmClearDesc: string
  confirmClearAction: string
  confirmReplaceTitle: string
  confirmReplaceDesc: string
  confirmReplaceDetail: string
  confirmReplaceAction: string

  dropOverlayText: string

  dialogOpenTitle: string
  dialogFilterAllMedia: string
  dialogFilterAudio: string
  dialogFilterVideo: string
  dialogSaveTitle: string
  dialogFilterWav: string

  statusReady: string
  statusExtractingVideo: string
  statusDecodingAudio: string
  statusOpenedHint: string
  statusTrimCancelled: string
  statusAnalyzingAudio: string
  statusNoSeamsFound: string
  statusAnalysisCancelled: string
  statusSnappedZeroCrossing: string
  statusExportCancelled: string
  statusExportWriting: string
  statusExportSaved: string
  statusExportSavedTagged: string
  statusExportSavedSplit: string

  errorUnsupportedFormat: string
  errorDecodeFailed: string
  errorLoadPrefix: string
  errorOpenDialogPrefix: string
  errorSeamRecalcPrefix: string
  errorTrimPrefix: string
  errorAnalysisPrefix: string
  errorSnapPrefix: string
  errorPlaybackPrefix: string
  errorAuditionPrefix: string
  errorExportPrefix: string

  stagePrepare: string
  stageStft: string
  stageHpss: string
  stageChromaVocal: string
  stageTempo: string
  stageSearch: string
  stagePhase: string
  stageSelect: string
  stageRendering: string
  stageDone: string

  studioModeGroupAria: string
  studioModeLoop: string
  studioModeTransition: string
  studioModeMashup: string

  loopScopeAria: string
  loopScopeSection: string
  loopScopeSectionTitle: string
  loopScopeFullTrack: string
  loopScopeFullTrackTitle: string
  fullLoopStrategyAria: string
  fullLoopEdgeWrap: string
  fullLoopEdgeWrapTitle: string
  fullLoopTailFoldback: string
  fullLoopTailFoldbackTitle: string
  fullLoopMicroLock: string
  fullLoopMicroLockTitle: string
  sidebarFindFullLoop: string
  sidebarEmptyFullTrackIdle: string

  trackALabel: string
  trackBLabel: string
  mixLoadTrackB: string
  mixChangeTrackB: string
  mixClearTrackB: string
  mixTrackBEmptyTitle: string
  mixTrackBEmptyHint: string
  mixTrackBLoading: string
  mixDialogOpenTrackBTitle: string
  mixCompatibilityExact: string
  mixCompatibilityClose: string
  mixCompatibilityShift: string
  mixVocalSafe: string
  mixVocalClash: string
  mixBpmUnknown: string
  mixKeyUnknown: string
  mixMatchTitle: string
  mixStatusRendering: string
  mixStatusReady: string
  mixErrorPrefix: string
  mixErrorLoadBPrefix: string

  transitionWorkspaceAria: string
  transitionDecksTitle: string
  transitionDeckACanvasAria: string
  transitionDeckBCanvasAria: string
  transitionExitLabel: string
  transitionEntryLabel: string
  transitionOverlapLabel: string
  transitionInspectorTitle: string
  transitionCurveCanvasAria: string
  transitionLegendLow: string
  transitionLegendHigh: string
  transitionStyleLabel: string
  transitionStyleAria: string
  transitionStyleBassSwap: string
  transitionStyleSmooth: string
  transitionStyleFilter: string
  transitionStyleEcho: string
  transitionBarsLabel: string
  transitionBarsAria: string
  transitionKeyMatch: string
  transitionKeyMatchTitle: string
  transitionTempoRamp: string
  transitionTempoRampTitle: string
  transitionPitchBLabel: string
  transitionPitchBAria: string
  transitionSidebarTitle: string
  transitionFindBtn: string
  transitionReanalyzeTitle: string
  transitionEmptyIdle: string
  transitionEmptyNoTrackB: string
  transitionEmptyAnalyzing: string
  transitionNoResults: string
  transportTestTransition: string
  transportTestTransitionTitle: string

  mashupWorkspaceAria: string
  mashupDecksTitle: string
  mashupDeckACanvasAria: string
  mashupDeckBCanvasAria: string
  mashupInspectorTitle: string
  mashupCurveCanvasAria: string
  mashupLegendA: string
  mashupLegendB: string
  mashupLegendDuck: string
  mashupRoleLabel: string
  mashupRoleAria: string
  mashupRoleABeatBVocal: string
  mashupRoleBBeatAVocal: string
  mashupRoleBlend: string
  mashupRoleCustom: string
  mashupTargetBpmLabel: string
  mashupTargetBpmAria: string
  mashupPitchALabel: string
  mashupPitchBLabel: string
  mashupBalanceLabel: string
  mashupBalanceAria: string
  mashupBassSourceLabel: string
  mashupBassSourceAria: string
  mashupBassAuto: string
  mashupBassA: string
  mashupBassB: string
  mashupBassBoth: string
  mashupSeparationLabel: string
  mashupSeparationAria: string
  mashupDuckingLabel: string
  mashupDuckingAria: string
  mashupSidebarTitle: string
  mashupFindBtn: string
  mashupReanalyzeTitle: string
  mashupEmptyIdle: string
  mashupEmptyNoTrackB: string
  mashupEmptyAnalyzing: string
  mashupNoResults: string
  mashupOffsetLabel: string
  unitSemitones: string
  unitDb: string
}

export interface I18nContextValue {
  locale: Locale
  setLocale: (locale: Locale) => void
  t: TranslationMap
}
