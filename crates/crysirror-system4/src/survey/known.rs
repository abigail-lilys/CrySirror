//! Which functions of the native libraries the player answers, for a report
//! about a game. Names only: a function may still refuse arguments it does not know.
pub(super) const KNOWN: &[(&str, &str)] = &[
    (
        "ACXLoader",
        "GetDataInt GetDataString GetDataStruct GetNumofColumn GetNumofLine Load Release",
    ),
    (
        "ACXLoaderP2",
        "GetDataInt GetDataIntByKey GetDataString GetDataStringByKey GetDataStruct GetError \
         GetNumofColumn GetNumofLine Load Release",
    ),
    ("ADVSYS", "Init KEY_IsDown SYSTEM_IsResetOnce"),
    (
        "AFAFactory",
        "GetCountOfSearchData GetSearchTitleByIndex IsExistArchive LoadArchive \
         PrefixSearchTitle SearchTitle SuffixSearchTitle",
    ),
    ("AliceLogo", "Init Run SetWaveNum"),
    ("AliceLogo2", "Init Run SetWaveNum"),
    ("AliceLogo3", "Init Run SetWaveNum"),
    ("AliceLogo4", "Init Run SetWaveNum"),
    ("AliceLogo5", "Init Run"),
    (
        "AnteaterADVEngine",
        "ADVLogList_AddNewLine ADVLogList_AddNewPage ADVLogList_AddText ADVLogList_AddVoice \
         ADVLogList_Clear ADVLogList_GetADVLogText ADVLogList_GetADVLogVoice \
         ADVLogList_GetNumofADVLog ADVLogList_GetNumofADVLogText ADVLogList_GetNumofADVLogVoice \
         ADVLogList_IsEnable ADVLogList_Load ADVLogList_Save ADVLogList_SetEnable \
         ADVSceneKeeper_AddADVScene ADVSceneKeeper_Clear ADVSceneKeeper_GetADVScene \
         ADVSceneKeeper_GetNumofADVScene ADVSceneKeeper_Load ADVSceneKeeper_Save",
    ),
    ("Array", "NV_eneq NV_sceq"),
    (
        "BanMisc",
        "Fade FadePlay Init IsFade IsMute IsPlay LoadStruct SaveStruct SoundFade SoundIsPlay \
         SoundLoad SoundPlay SoundRelease SoundReverseLR SoundStop Stop",
    ),
    (
        "Bitarray",
        "Create Free FreeAll GetArray GetBit Numof SetArray SetBit",
    ),
    ("CGManager", "GetInfo Init IsExist LoadArchive"),
    (
        "CalcTable",
        "Add And Copy Div Get Init Mul Or Percent Run Set ShiftL ShiftR Sub Xor",
    ),
    (
        "ChrLoader",
        "GetName GetStatus Init IsExist LoadCG LoadSentence LoadWavFile",
    ),
    (
        "CommonSystemData",
        "GetDataBool GetDataFloat GetDataInt GetDataString LoadAtStartup SetDataBool \
         SetDataFloat SetDataInt SetDataString SetFullPathSaveFileName",
    ),
    ("Confirm", "ExistKeyFile Init"),
    (
        "Confirm2",
        "CheckProtectFile CreateKeyFile ExistKeyFile Init",
    ),
    (
        "Confirm3",
        "File_Close File_Create File_Open File_ReadByte File_ReadInt File_SetPos File_WriteInt \
         GetDrive GetHDDVolumeNumber GetRandom Init Initialize",
    ),
    (
        "CrayfishLogViewer",
        "AddText ClearText CloseViewer IsOpenedViewer OpenViewer SetSaveFolderName \
         SetWindowTitleName",
    ),
    ("Cursor", "Load Set"),
    ("DALKDemo", "Init Release Run Run2"),
    ("DALKEDemo", "Init"),
    ("Data", "Close Exist Open Read"),
    (
        "DataFile",
        "GetFloat GetInt GetNumofHorizontal GetNumofVertical GetString Open SarchInt SarchLabel \
         SarchString",
    ),
    ("Discord", "Update UpdateActivity"),
    (
        "DrawDungeon",
        "BeginLoad CalcConquer DeleteDrawSettingFile DrawLMap DrawMap GetBattleBack \
         GetDrawHalfFlag GetDrawSettingFlag GetEvFloor GetEvFloor2 GetEvWallE GetEvWallE2 \
         GetEvWallN GetEvWallN2 GetEvWallS GetEvWallS2 GetEvWallW GetEvWallW2 GetLoadingPercent \
         GetMapX GetMapY GetMapZ GetTexCeiling GetTexDoorE GetTexDoorN GetTexDoorS GetTexDoorW \
         GetTexFloor GetTexSound GetTexStair GetTexWallE GetTexWallN GetTexWallS GetTexWallW \
         Init IsDoorE IsDoorN IsDoorS IsDoorW IsDrawSettingFile IsEnter IsEnterE IsEnterN \
         IsEnterS IsEnterW IsFloor IsFloorFillTexture IsInMap IsLoading IsPVSData IsSSEFlag \
         IsStair IsStairE IsStairN IsStairS IsStairW IsSucceededLoading IsWallE IsWallN IsWallS \
         IsWallW LoadFromFile LoadTexture LoadWalkData Release RestartTimer SaveDrawSettingFlag \
         SaveWalkData SetCamera SetDirect3DMode SetDoorEAngle SetDoorNAngle SetDoorSAngle \
         SetDoorWAngle SetDrawFlag SetDrawHalfFlag SetDrawLMapFloor SetDrawMapFloor \
         SetDrawMapRadar SetEnter SetEnterE SetEnterN SetEnterS SetEnterW SetEvFloor \
         SetEvFloor2 SetEvRate SetEvWallE SetEvWallE2 SetEvWallN SetEvWallN2 SetEvWallS \
         SetEvWallS2 SetEvWallW SetEvWallW2 SetInterlaceMode SetMapAllViewFlag SetMapCG \
         SetSSEFlag SetTexCeiling SetTexDoorE SetTexDoorN SetTexDoorS SetTexDoorW SetTexFloor \
         SetTexWallE SetTexWallN SetTexWallS SetTexWallW SetWalked SetWalkedAll StopTimer",
    ),
    (
        "DrawDungeon14",
        "BeginLoad CalcConquer DeleteDrawSettingFile DrawLMap DrawMap GetBattleBack \
         GetDrawHalfFlag GetDrawMapObjectFlag GetDrawSettingFlag GetEvFloor GetEvFloor2 \
         GetEvWallE GetEvWallE2 GetEvWallN GetEvWallN2 GetEvWallS GetEvWallS2 GetEvWallW \
         GetEvWallW2 GetLoadingPercent GetMapX GetMapY GetMapZ GetTexCeiling GetTexDoorE \
         GetTexDoorN GetTexDoorS GetTexDoorW GetTexFloor GetTexSound GetTexStair GetTexWallE \
         GetTexWallN GetTexWallS GetTexWallW GetWalked Init IsDoorE IsDoorN IsDoorS IsDoorW \
         IsDrawSettingFile IsEnter IsEnterE IsEnterN IsEnterS IsEnterW IsFloor \
         IsFloorFillTexture IsInMap IsLoading IsPVSData IsSSEFlag IsStair IsStairE IsStairN \
         IsStairS IsStairW IsSucceededLoading IsWallE IsWallN IsWallS IsWallW LoadFromFile \
         LoadTexture LoadWalkData Release RestartTimer SaveDrawSettingFlag SaveWalkData \
         SetCamera SetDirect3DMode SetDoorEAngle SetDoorNAngle SetDoorSAngle SetDoorWAngle \
         SetDrawFlag SetDrawHalfFlag SetDrawLMapFloor SetDrawMapFloor SetDrawMapObjectFlag \
         SetDrawMapRadar SetEnter SetEnterE SetEnterN SetEnterS SetEnterW SetEvFloor \
         SetEvFloor2 SetEvRate SetEvWallE SetEvWallE2 SetEvWallN SetEvWallN2 SetEvWallS \
         SetEvWallS2 SetEvWallW SetEvWallW2 SetInterlaceMode SetLapFilter SetMapAllViewFlag \
         SetMapCG SetRasterAmp SetRasterScroll SetSSEFlag SetTexCeiling SetTexDoorE SetTexDoorN \
         SetTexDoorS SetTexDoorW SetTexFloor SetTexWallE SetTexWallN SetTexWallS SetTexWallW \
         SetWalked SetWalkedAll StopTimer",
    ),
    (
        "DrawDungeon2",
        "BeginLoad CalcConquer DeleteDrawSettingFile DrawLMap DrawMap GetBattleBack \
         GetDrawHalfFlag GetDrawSettingFlag GetEvFloor GetEvFloor2 GetEvWallE GetEvWallE2 \
         GetEvWallN GetEvWallN2 GetEvWallS GetEvWallS2 GetEvWallW GetEvWallW2 GetExitPos \
         GetLoadingPercent GetMapStep GetMapX GetMapY GetMapZ GetPlayerStartPos GetTexCeiling \
         GetTexDoorE GetTexDoorN GetTexDoorS GetTexDoorW GetTexFloor GetTexSound GetTexStair \
         GetTexWallE GetTexWallN GetTexWallS GetTexWallW Init IsDoorE IsDoorN IsDoorS IsDoorW \
         IsDrawSettingFile IsEnter IsEnterE IsEnterN IsEnterS IsEnterW IsFloor \
         IsFloorFillTexture IsInMap IsLoading IsPVSData IsSSEFlag IsStair IsStairE IsStairN \
         IsStairS IsStairW IsSucceededLoading IsWallE IsWallN IsWallS IsWallW LoadFromFile \
         LoadTexture LoadWalkData PaintStep Release RestartTimer SaveDrawSettingFlag \
         SaveWalkData SetCamera SetDirect3DMode SetDoorEAngle SetDoorNAngle SetDoorSAngle \
         SetDoorWAngle SetDrawFlag SetDrawHalfFlag SetDrawLMapFloor SetDrawMapFloor \
         SetDrawMapRadar SetEnter SetEnterE SetEnterN SetEnterS SetEnterW SetEvFloor \
         SetEvFloor2 SetEvRate SetEvWallE SetEvWallE2 SetEvWallN SetEvWallN2 SetEvWallS \
         SetEvWallS2 SetEvWallW SetEvWallW2 SetInterlaceMode SetMapAllViewFlag SetMapCG \
         SetSSEFlag SetTexCeiling SetTexDoorE SetTexDoorN SetTexDoorS SetTexDoorW SetTexFloor \
         SetTexWallE SetTexWallN SetTexWallS SetTexWallW SetWalked SetWalkedAll StopTimer",
    ),
    ("DrawEffect", "Begin Draw End"),
    (
        "DrawField",
        "Atan2 BeginLoad BeginLoadTexture CalcShadowMap CosDeg DrawLMap DrawMap GetBackColor \
         GetCharaNumMax GetDirect3DMode GetDoorEAngle GetDoorELock GetDoorNAngle GetDoorNLock \
         GetDoorSAngle GetDoorSLock GetDoorWAngle GetDoorWLock GetDrawFlag GetDrawHalfFlag \
         GetDrawObjFlag GetEvFloor GetEvFloor2 GetEvWallE GetEvWallE2 GetEvWallN GetEvWallN2 \
         GetEvWallS GetEvWallS2 GetEvWallW GetEvWallW2 GetLoadPercent GetLoadTexturePercent \
         GetMapX GetMapY GetMapZ GetPolyObj GetPolyObjMag GetPolyObjOffsetX GetPolyObjOffsetY \
         GetPolyObjOffsetZ GetPolyObjRotateH GetSphereColor GetSphereTheta GetTexCeiling \
         GetTexDoorE GetTexDoorN GetTexDoorS GetTexDoorW GetTexFloor GetTexSound GetTexWallE \
         GetTexWallN GetTexWallS GetTexWallW Init IsDoorE IsDoorN IsDoorS IsDoorW IsEnter \
         IsEnterE IsEnterN IsEnterS IsEnterW IsFloor IsInMap IsLoadEnd IsLoadSucceeded \
         IsLoadTextureEnd IsLoadTextureSucceeded IsPVSData IsStair IsStairE IsStairN IsStairS \
         IsStairW IsWallE IsWallN IsWallS IsWallW LoadFromFile LoadTexture Release \
         SaveDrawSettingFlag SetBackColor SetCamera SetCenterOffsetY SetCharaCG SetCharaCGInfo \
         SetCharaPos SetCharaShow SetCharaSprite SetDirect3DMode SetDoorEAngle SetDoorELock \
         SetDoorNAngle SetDoorNLock SetDoorSAngle SetDoorSLock SetDoorWAngle SetDoorWLock \
         SetDrawFlag SetDrawHalfFlag SetDrawLMapFloor SetDrawMapFloor SetDrawObjFlag \
         SetDrawShadowMap SetEnter SetEnterE SetEnterN SetEnterS SetEnterW SetEvFloor \
         SetEvFloor2 SetEvRate SetEvWallE SetEvWallE2 SetEvWallN SetEvWallN2 SetEvWallS \
         SetEvWallS2 SetEvWallW SetEvWallW2 SetHideDrawMapFloor SetInterlaceMode SetLooked \
         SetMapAllViewFlag SetMapCG SetPerspective SetPlayerPos SetPolyObj SetPolyObjMag \
         SetPolyObjOffsetX SetPolyObjOffsetY SetPolyObjOffsetZ SetPolyObjRotateH \
         SetShadowTexCeiling SetShadowTexFloor SetShadowTexWallE SetShadowTexWallN \
         SetShadowTexWallS SetShadowTexWallW SetSphereColor SetSphereTheta SetTexCeiling \
         SetTexDoorE SetTexDoorN SetTexDoorS SetTexDoorW SetTexFloor SetTexWallE SetTexWallN \
         SetTexWallS SetTexWallW SetWalked SinDeg Sqrt StopLoad StopLoadTexture TanDeg \
         TransPos2DToPos3DOnPlane TransPos3DToPos2D UpdateTexture",
    ),
    (
        "DrawGraph",
        "AddDA_DAxSA Blend BlendAMap BlendAMapAlpha BlendAMapAlphaSrcBright BlendAMapBright \
         BlendAMapColor BlendAMapColorAlpha BlendAMapSrcOnly BlendAddSatur BlendDA_DAxSA \
         BlendMultiply BlendScreen BlendScreenAlpha BlendSrcBright BlendUseAMapColor \
         BrightDestOnly Copy CopyAMap CopyAMapHeightBlur CopyAMapMax CopyAMapMin \
         CopyAMapWidthBlur CopyBright CopyColorReverse CopyGrayscale CopyHeightBlur CopyReduce \
         CopyReduceAMap CopyReverseAMapLR CopyReverseAMapUD CopyReverseLR CopyReverseLRWithAMap \
         CopyReverseUD CopyReverseUDWithAMap CopyRotZoom CopyRotZoom2Bilinear CopyRotZoomAMap \
         CopyRotZoomUseAMap CopyRotateX CopyRotateXFixD CopyRotateXFixDUseAMap CopyRotateXFixU \
         CopyRotateXFixUUseAMap CopyRotateXUseAMap CopyRotateY CopyRotateYFixL \
         CopyRotateYFixLUseAMap CopyRotateYFixR CopyRotateYFixRUseAMap CopyRotateYUseAMap \
         CopySprite CopyStretch CopyStretchAMap CopyStretchAMapInterp \
         CopyStretchBilinearWithAlphaMap CopyStretchBlend CopyStretchBlendAMap \
         CopyStretchInterp CopyStretchWithAlphaMap CopyTextureWrap CopyTextureWrapAlpha \
         CopyUseAMapBorder CopyUseAMapUnder CopyWidthBlur CopyWithAlphaMap DrawColorPolygon \
         DrawDeformedSpriteBilinear DrawLine DrawLineToAMap DrawPolygon DrawTextToAMap \
         DrawTextToPMap Fill FillAMap FillAMapGradationUD FillAMapOverBorder \
         FillAMapUnderBorder FillAlphaColor FillMultiply FillScreen FillWithAlpha GetAlphaColor \
         GetFontColor GetFontName GetFontSize GetFontSpace GetFontStrikeOut GetFontUnderline \
         GetFontWeight GetPixelColor SaturDP_DPxSA ScreenDA_DAxSA SetFontColor SetFontName \
         SetFontSize SetFontSpace SetFontStrikeOut SetFontUnderline SetFontWeight \
         SpriteCopyAMap SubDA_DAxSA",
    ),
    (
        "DrawMovie",
        "Draw GetCount IsEnd Load Release Run SetVolume",
    ),
    (
        "DrawMovie2",
        "Draw GetCount IsEnd Load Release Run SetInnerVolume SetVolume UpdateVolume",
    ),
    (
        "DrawMovie3",
        "Draw GetCount IsEnd Load Release Run SetInnerVolume UpdateVolume",
    ),
    (
        "DrawNumeral",
        "GetSingleWidth GetValue LoadCG Register SetBrightness SetValue UnloadCG Unregister",
    ),
    ("DrawPluginManager", "IsLoad Load"),
    (
        "DrawRain",
        "Init Release SetAngle SetLength SetNumofLine SetSpeed Start",
    ),
    (
        "DrawRipple",
        "Init Release SetClipAMap SetNumof SetSize SetSpeed SetTime Start",
    ),
    (
        "DrawSimpleText",
        "DrawToAlphaMap GetPitch GetSize GetWeight SetPitch SetSize SetWeight",
    ),
    (
        "DrawSnow",
        "Init Release SetMaxAmp SetMaxTime SetNumof SetSurface SetType Start",
    ),
    (
        "File",
        "Close Copy Delete GetFind GetTime MakeDirectory Open Read SetFind Write",
    ),
    (
        "File2",
        "Close OpenArchiveForRead OpenForRead OpenForWrite ReadByte ReadFloat ReadInt \
         ReadString WriteByte WriteFloat WriteInt WriteString",
    ),
    (
        "FileOperation",
        "CopyFile CreateFolder DeleteFile DeleteFolder ExistFile ExistFolder GetFileList \
         GetFileSize GetFolderList",
    ),
    ("FillAngle", "FillAngleAMAP"),
    (
        "GUIEngine",
        "BeginInput CheckBoxChecked EndInput GetButtonB GetButtonCGName \
         GetButtonClickSoundNumber GetButtonFontProperty GetButtonG \
         GetButtonOnCursorSoundNumber GetButtonR GetButtonText GetCheckBoxB GetCheckBoxCGName \
         GetCheckBoxClickSoundNumber GetCheckBoxFontProperty GetCheckBoxG \
         GetCheckBoxOnCursorSoundNumber GetCheckBoxR GetCheckBoxText GetClickNumber \
         GetDelegateIndex GetFreeNumber GetHScrollbarCGName GetHScrollbarClickSoundNumber \
         GetHScrollbarLeftWidth GetHScrollbarMoveSizeByButton GetHScrollbarOnCursorSoundNumber \
         GetHScrollbarRightWidth GetHScrollbarScrollPos GetHScrollbarTotalSize \
         GetHScrollbarViewSize GetMessageDelegateIndex GetMessagePartsNumber GetMessageType \
         GetMessageVariableBool GetMessageVariableCount GetMessageVariableFloat \
         GetMessageVariableInt GetMessageVariableString GetMessageVariableType \
         GetVScrollbarCGName GetVScrollbarClickSoundNumber GetVScrollbarDownHeight \
         GetVScrollbarMoveSizeByButton GetVScrollbarOnCursorSoundNumber GetVScrollbarScrollPos \
         GetVScrollbarTotalSize GetVScrollbarUpHeight GetVScrollbarViewSize Init IsButtonDrag \
         IsButtonEnable IsButtonPixelDecide IsCheckBoxChecked IsCheckBoxDrag IsExist Load \
         Parts_AddAddFilterToPartsConstructionProcess \
         Parts_AddCopyCutCGToPartsConstructionProcess \
         Parts_AddCopyTextToPartsConstructionProcess Parts_AddCreateCGToProcess \
         Parts_AddCreatePixelOnlyToPartsConstructionProcess \
         Parts_AddCreateToPartsConstructionProcess Parts_AddDrawCutCGToPartsConstructionProcess \
         Parts_AddDrawLineToPartsConstructionProcess \
         Parts_AddDrawRectToPartsConstructionProcess \
         Parts_AddDrawTextToPartsConstructionProcess \
         Parts_AddFillAMapToPartsConstructionProcess \
         Parts_AddFillAlphaColorToPartsConstructionProcess \
         Parts_AddFillGradationHorizonToPartsConstructionProcess \
         Parts_AddFillToPartsConstructionProcess \
         Parts_AddFillWithAlphaToPartsConstructionProcess \
         Parts_AddGrayFilterToPartsConstructionProcess Parts_AddMotionAlpha Parts_AddMotionCG \
         Parts_AddMotionHGaugeRate Parts_AddMotionMagX Parts_AddMotionMagY \
         Parts_AddMotionNumeralNumber Parts_AddMotionPos Parts_AddMotionRotateX \
         Parts_AddMotionRotateY Parts_AddMotionRotateZ Parts_AddMotionSound \
         Parts_AddMotionVGaugeRate Parts_AddMotionVibrationSize \
         Parts_AddMulFilterToPartsConstructionProcess Parts_AddPartsText \
         Parts_AddWholeMotionVibrationSize Parts_BackPartsFlatBeginFrame Parts_BeginMotion \
         Parts_BuildPartsConstructionProcess Parts_ClearPartsConstructionProcess \
         Parts_CreateParts3DLayerPluginID Parts_DeletePartsTopTextLine Parts_EndMotion \
         Parts_ExistsFlatFile Parts_GetAddColor Parts_GetInputState Parts_GetMultiplyColor \
         Parts_GetOnCursorShowLinkPartsNumber Parts_GetParentPartsNumber \
         Parts_GetParts3DLayerPluginID Parts_GetPartsAlpha \
         Parts_GetPartsAlphaClipperPartsNumber Parts_GetPartsCGName Parts_GetPartsClickable \
         Parts_GetPartsDrag Parts_GetPartsDrawFilter Parts_GetPartsFlatCurrentFrameNumber \
         Parts_GetPartsFlatEndFrame Parts_GetPartsHeight Parts_GetPartsMagX Parts_GetPartsMagY \
         Parts_GetPartsMessageWindowShowLink Parts_GetPartsOriginPosMode \
         Parts_GetPartsPassCursor Parts_GetPartsRotateX Parts_GetPartsRotateY \
         Parts_GetPartsRotateZ Parts_GetPartsShow Parts_GetPartsSpeedupRateByMessageSkip \
         Parts_GetPartsUpperLeftPosX Parts_GetPartsUpperLeftPosY Parts_GetPartsWidth \
         Parts_GetPartsX Parts_GetPartsY Parts_GetPartsZ Parts_GetSoundNumber \
         Parts_GoFramePartsFlat Parts_IsCursorIn Parts_IsMotion Parts_IsPartsFlatEnd \
         Parts_ReleaseParts3DLayerPluginID Parts_SeekEndMotion Parts_SetAddColor Parts_SetAlpha \
         Parts_SetClickMissSoundNumber Parts_SetClickable Parts_SetDrag Parts_SetFont \
         Parts_SetHGaugeCG Parts_SetHGaugeRate Parts_SetHGaugeSurfaceArea Parts_SetInputState \
         Parts_SetLoopCG Parts_SetLoopCGSurfaceArea Parts_SetMultiplyColor Parts_SetNumeralCG \
         Parts_SetNumeralFont Parts_SetNumeralLength \
         Parts_SetNumeralLinkedCGNumberWidthWidthList Parts_SetNumeralNumber \
         Parts_SetNumeralShowComma Parts_SetNumeralSpace Parts_SetNumeralSurfaceArea \
         Parts_SetOnCursorShowLinkPartsNumber Parts_SetParentPartsNumber \
         Parts_SetPartsAlphaClipperPartsNumber Parts_SetPartsCG Parts_SetPartsCGDetectionSize \
         Parts_SetPartsCGDetectionSurfaceArea Parts_SetPartsCGSurfaceArea \
         Parts_SetPartsConstructionSurfaceArea Parts_SetPartsDrawFilter Parts_SetPartsFlat \
         Parts_SetPartsFlatAndStop Parts_SetPartsFlatSurfaceArea Parts_SetPartsFontBoldWeight \
         Parts_SetPartsFontColor Parts_SetPartsFontEdgeColor Parts_SetPartsFontEdgeWeight \
         Parts_SetPartsFontSize Parts_SetPartsFontType Parts_SetPartsMagX Parts_SetPartsMagY \
         Parts_SetPartsMessageWindowShowLink Parts_SetPartsOriginPosMode \
         Parts_SetPartsPixelDecide Parts_SetPartsRectangleDetectionSize \
         Parts_SetPartsRectangleDetectionSurfaceArea Parts_SetPartsRotateX \
         Parts_SetPartsRotateY Parts_SetPartsRotateZ Parts_SetPartsTextSurfaceArea \
         Parts_SetPassCursor Parts_SetPos Parts_SetResetTimerByChangeInputStatus Parts_SetShow \
         Parts_SetSoundNumber Parts_SetSpeedupRateByMessageSkip Parts_SetText \
         Parts_SetTextCharSpace Parts_SetTextLineSpace Parts_SetThumbnailMode \
         Parts_SetThumbnailReductionSize Parts_SetVGaugeCG Parts_SetVGaugeRate \
         Parts_SetVGaugeSurfaceArea Parts_SetZ Parts_StartPartsFlat \
         Parts_StepPartsFlatFinalFrame Parts_StopPartsFlat Parts_UpdateMotionTime PopMessage \
         Release ReleaseAll ReleaseAllWithoutSystem ReleaseMessage Save SaveWithoutHideParts \
         SetButtonCGName SetButtonClickSoundNumber SetButtonDrag SetButtonEnable \
         SetButtonFontProperty SetButtonOnCursorSoundNumber SetButtonPixelDecide SetButtonText \
         SetCheckBoxCGName SetCheckBoxClickSoundNumber SetCheckBoxDrag SetCheckBoxFontProperty \
         SetCheckBoxOnCursorSoundNumber SetCheckBoxText SetDelegateIndex SetFocus \
         SetHScrollbarCGName SetHScrollbarClickSoundNumber SetHScrollbarLeftWidth \
         SetHScrollbarMoveSizeByButton SetHScrollbarOnCursorSoundNumber SetHScrollbarRightWidth \
         SetHScrollbarScrollPos SetHScrollbarTotalSize SetHScrollbarViewSize \
         SetVScrollbarCGName SetVScrollbarClickSoundNumber SetVScrollbarDownHeight \
         SetVScrollbarMoveSizeByButton SetVScrollbarOnCursorSoundNumber SetVScrollbarScrollPos \
         SetVScrollbarTotalSize SetVScrollbarUpHeight SetVScrollbarViewSize \
         StopSoundWithoutSystemSound UpdateComponent UpdateInputState UpdateParts",
    ),
    (
        "GoatGUIEngine",
        "AddCreatePixelOnlyToPartsConstructionProcess AddCreateToPartsConstructionProcess \
         AddDrawRectToPartsConstructionProcess AddDrawTextToPartsConstructionProcess \
         AddFillAMapToPartsConstructionProcess AddFillAlphaColorToPartsConstructionProcess \
         AddFillGradationHorizonToPartsConstructionProcess AddFillToPartsConstructionProcess \
         AddFillWithAlphaToPartsConstructionProcess AddMotionAlpha AddMotionCG \
         AddMotionHGaugeRate AddMotionMagX AddMotionMagY AddMotionNumeralNumber AddMotionPos \
         AddMotionRotateX AddMotionRotateY AddMotionRotateZ AddMotionSound AddMotionVGaugeRate \
         AddMotionVibrationSize AddPartsText AddWholeMotionVibrationSize \
         BackPartsFlashBeginFrame BeginClick BeginMotion BuildPartsConstructionProcess \
         ClearPartsConstructionProcess DeletePartsTopTextLine EndClick EndMotion GetAddColor \
         GetClickPartsNumber GetMotionEndTime GetMultiplyColor GetPartsAlpha GetPartsCGName \
         GetPartsCGNumber GetPartsClickable GetPartsFlashCurrentFrameNumber \
         GetPartsFlashEndFrame GetPartsMessageWindowShowLink GetPartsOriginPosMode GetPartsShow \
         GetPartsX GetPartsY GetPartsZ GoFramePartsFlash Init IsMotion IsPartsFlashEnd Load \
         ReleaseAllParts ReleaseAllPartsWithoutSystem ReleaseParts Save SetAddColor SetAlpha \
         SetClickMissSoundNumber SetClickable SetFont SetHGaugeCG SetHGaugeRate SetLoopCG \
         SetMotionTime SetMultiplyColor SetNumeralCG SetNumeralLinkedCGNumberWidthWidthList \
         SetNumeralNumber SetNumeralShowComma SetNumeralSpace SetOnCursorShowLinkPartsNumber \
         SetParentPartsNumber SetPartsAlphaClipperPartsNumber SetPartsCG \
         SetPartsClickSoundNumber SetPartsDrawFilter SetPartsFlash SetPartsFlashAndStop \
         SetPartsFontBoldWeight SetPartsFontColor SetPartsFontEdgeColor SetPartsFontEdgeWeight \
         SetPartsFontSize SetPartsFontType SetPartsGroupDecideClick SetPartsGroupDecideOnCursor \
         SetPartsGroupNumber SetPartsMagX SetPartsMagY SetPartsMessageWindowShowLink \
         SetPartsOnCursorSoundNumber SetPartsOriginPosMode SetPartsPixelDecide \
         SetPartsRectangleDetectionSize SetPartsRotateX SetPartsRotateY SetPartsRotateZ SetPos \
         SetShow SetText SetTextCharSpace SetTextLineSpace SetThumbnailMode \
         SetThumbnailReductionSize SetVGaugeCG SetVGaugeRate SetZ StartPartsFlash \
         StepPartsFlashFinalFrame StopPartsFlash Update",
    ),
    (
        "Gpx2Plus",
        "Blend BlendAMap BlendAMapAlpha BlendAMapColorAlpha Copy CopyAMap CopyBright \
         CopyReverseAMapLR CopyReverseLR CopyReverseUD CopySprite CopyStretch \
         CopyStretchBlendAMap CopyStretchReduce CopyStretchReduceAMap Create CreatePixelOnly \
         DrawText DrawTextToAMap EffectCopy Fill FillAMap FillAlphaColor Free FreeAll \
         GetFontColor GetFontSize GetFontSpace GetFontStrikeOut GetFontUnderline GetFontWeight \
         GetHeight GetPixsel GetWidth Init IsAlpha IsPixel LoadCG MsgAddText MsgClearText \
         MsgDraw SetFontColor SetFontName SetFontSize SetFontSpace SetFontStrikeOut \
         SetFontUnderline SetFontWeight Update",
    ),
    ("HTTPDownloader", "Get Post"),
    (
        "IbisInputEngine",
        "Joystick_ClearCaptureFlag Joystick_GetAxis Joystick_GetNumofDevice Joystick_IsKeyDown \
         Key_IsDown MouseWheel_ClearCount MouseWheel_GetCount Mouse_GetPos \
         Mouse_HideByStepMessage Mouse_HideCursorByGame Mouse_MovePosImmediately",
    ),
    (
        "InputDevice",
        "ClearKeyDownFlag ClearWheelCount GetCsrPos GetWheelCountBack GetWheelCountForward Init \
         IsKeyDown SetCsrPos",
    ),
    (
        "InputString",
        "Begin ClearResultString CloseIME Converts End GetResultString Inputs OpenIME SetFont \
         SetPos SetResultString",
    ),
    (
        "MADLoader",
        "Close Copy CopyGrayscale CopyGrayscaleReverseLR CopyReverseLR Delete GetDrawMethod \
         GetDrawMethodFromFile GetLoadNumof GetNumof GetNumofFromFile GetSize GetSizeFromFile \
         GetTotalTime GetTotalTimeFromFile IsKeepLastFrame IsKeepLastFrameFromFile IsLoading \
         IsLoop IsLoopFromFile Open",
    ),
    (
        "MainEXFile",
        "A2Exists A2Float A2Handle A2Int A2String A2Type AExists AFloat AHandle AInt AString \
         AType Col Exists Float GetEXName GetEXNameCount GetNodeName GetNodeNameCount \
         GetRowAtIntKey GetRowAtStringKey Handle IA2Exists IA2Float IA2Handle IA2Int IA2String \
         IA2Type Int RA2Exists RA2Float RA2Handle RA2Int RA2String RA2Type ReloadDebugEXFile \
         Row SA2Exists SA2Float SA2Handle SA2Int SA2String SA2Type String Type",
    ),
    ("MainSurface", "GetOverlayFlag SetOverlayFlag"),
    ("MamanyoDemo", "Init Run"),
    ("MamanyoSDemo", "Init"),
    (
        "MapLoader",
        "GetFigure GetLevel GetTurn IsExist IsMove Load LoadCG LoadUnitBackCG Release",
    ),
    ("MarmotModelEngine", "Update"),
    (
        "Math",
        "Abs AbsF Acos Asin Atan Atan2 BezierCurve Ceil Cos Log Log10 Max MaxF Min MinF Pow \
         Rand RandF RandTable RandTable2 RandTable2Init RandTableInit SetRandMode SetSeed \
         SetSeedByCurrentTime Sin Sqrt Swap SwapF Tan",
    ),
    ("MenuMsg", "GetEnable GetState Init SetEnable SetState"),
    (
        "MonsterInfo",
        "GetBeginFrame GetBeginLoopFrame GetCameraSetting GetColumnHeight GetColumnPos \
         GetColumnRadius GetDrawShadow GetEndFrame GetEndLoopFrame GetMakeShadow \
         GetMotionDataName GetMotionEffectName GetMotionName GetMotionType GetNumof \
         GetNumofMotion GetPolyName GetPosX GetPosY GetPosZ GetScale GetShadowBoxSizeX \
         GetShadowBoxSizeY GetShadowBoxSizeZ GetShadowOffsetX GetShadowOffsetY GetShadowOffsetZ \
         GetShadowVolumeBoneRadius GetSpecular GetViewName GetWearEffectName Load Release",
    ),
    (
        "MsgLogManager",
        "AddInt AddString GetInt GetInterface GetString GetType Load Numof Save SetLineMax",
    ),
    (
        "MsgLogViewer",
        "Add Clear ConvertFromMsgLogManager Get Numof",
    ),
    (
        "MsgSkip",
        "GetEnable GetFlag GetNumofFlag GetNumofMsg GetState Init SetEnable SetFlag SetState \
         UseFlag",
    ),
    ("MusicSystem", "SetErrorOutput"),
    (
        "NewFont",
        "DrawChar DrawShadowChar GetTextPos GetTextX GetTextY MeasureChar SetTextMetrics \
         SetTextPos SetTextX SetTextY",
    ),
    (
        "OutputLog",
        "Clear Create DisableAutoSave EnableAutoSave Output Save",
    ),
    (
        "P3MapSprite",
        "Copy CopyMatrix Create CreateMatrixPixel Delete",
    ),
    ("P3SquareSprite", "Copy"),
    (
        "PartsEngine",
        "AddAddFilterToPartsConstructionProcess AddComponentMotionAddColor \
         AddComponentMotionAlpha AddComponentMotionCG AddComponentMotionHGaugeRate \
         AddComponentMotionMagX AddComponentMotionMagY AddComponentMotionMulColor \
         AddComponentMotionNumeralNumber AddComponentMotionPos AddComponentMotionRotateX \
         AddComponentMotionRotateY AddComponentMotionRotateZ AddComponentMotionVGaugeRate \
         AddComponentMotionVibrationSize AddController AddCopyCutCGToPartsConstructionProcess \
         AddCopyTextToPartsConstructionProcess AddCreateCGToProcess \
         AddCreatePixelOnlyToPartsConstructionProcess AddCreateToPartsConstructionProcess \
         AddDrawCutCGToPartsConstructionProcess AddDrawRectToPartsConstructionProcess \
         AddDrawTextToPartsConstructionProcess AddFillAMapToPartsConstructionProcess \
         AddFillAlphaColorToPartsConstructionProcess \
         AddFillGradationHorizonToPartsConstructionProcess AddFillToPartsConstructionProcess \
         AddFillWithAlphaToPartsConstructionProcess AddGrayFilterToPartsConstructionProcess \
         AddMotionAlpha AddMotionCG AddMotionHGaugeRate AddMotionMagX AddMotionMagY \
         AddMotionNumeralNumber AddMotionPos AddMotionRotateX AddMotionRotateY AddMotionRotateZ \
         AddMotionSound AddMotionVGaugeRate AddMotionVibrationSize \
         AddMulFilterToPartsConstructionProcess AddPartsText AddWholeMotionVibrationSize \
         BackPartsFlashBeginFrame BeginInput BeginMotion BuildPartsConstructionProcess \
         CheckBoxChecked ClearBackScene ClearPartsConstructionProcess DeletePartsTopTextLine \
         EndInput EndMotion ExistsFlashFile GetAddColor GetButtonB GetButtonCGName \
         GetButtonClickSoundNumber GetButtonFlatName GetButtonFontProperty GetButtonG \
         GetButtonOnCursorSoundNumber GetButtonR GetButtonText GetCheckBoxB GetCheckBoxCGName \
         GetCheckBoxClickSoundNumber GetCheckBoxFlatName GetCheckBoxFontProperty GetCheckBoxG \
         GetCheckBoxOnCursorSoundNumber GetCheckBoxR GetCheckBoxText GetClickNumber \
         GetClickPartsNumber GetComponentAddColorB GetComponentAddColorG GetComponentAddColorR \
         GetComponentAlpha GetComponentAlphaClipper GetComponentDrawFilter GetComponentHeight \
         GetComponentMagX GetComponentMagY GetComponentMarginBottom GetComponentMarginLeft \
         GetComponentMarginRight GetComponentMarginTop GetComponentMulColorB \
         GetComponentMulColorG GetComponentMulColorR GetComponentOriginPosMode GetComponentPosX \
         GetComponentPosY GetComponentPosZ GetComponentRotateX GetComponentRotateY \
         GetComponentRotateZ GetComponentSpeedupRateByMessageSkip GetComponentType \
         GetComponentWidth GetDelegateIndex GetFreeNumber GetFreeSystemPartsNumber \
         GetFreeSystemPartsNumberNotSaved GetHScrollbarCGName GetHScrollbarClickSoundNumber \
         GetHScrollbarFlatName GetHScrollbarLeftWidth GetHScrollbarMoveSizeByButton \
         GetHScrollbarOnCursorSoundNumber GetHScrollbarRightWidth GetHScrollbarScrollPos \
         GetHScrollbarScrollRate GetHScrollbarTotalSize GetHScrollbarViewSize GetInputState \
         GetLayoutBoxAlign GetLayoutBoxLayoutType GetLayoutBoxReturnSize \
         GetMessageDelegateIndex GetMessagePartsNumber GetMessageType GetMessageVariableBool \
         GetMessageVariableCount GetMessageVariableFloat GetMessageVariableInt \
         GetMessageVariableString GetMessageVariableType GetMultiplyColor GetPartsAlpha \
         GetPartsCGName GetPartsClickable GetPartsFlashCurrentFrameNumber GetPartsFlashEndFrame \
         GetPartsHeight GetPartsMessageWindowShowLink GetPartsOriginPosMode GetPartsPassCursor \
         GetPartsShow GetPartsSpeedupRateByMessageSkip GetPartsUpperLeftPosX \
         GetPartsUpperLeftPosY GetPartsWidth GetPartsX GetPartsY GetPartsZ GetSoundNumber \
         GetVScrollbarCGName GetVScrollbarClickSoundNumber GetVScrollbarDownHeight \
         GetVScrollbarFlatName GetVScrollbarMoveSizeByButton GetVScrollbarOnCursorSoundNumber \
         GetVScrollbarScrollPos GetVScrollbarScrollRate GetVScrollbarTotalSize \
         GetVScrollbarUpHeight GetVScrollbarViewSize GoFramePartsFlash Init IsButtonDrag \
         IsButtonEnable IsButtonPixelDecide IsCheckBoxChecked IsCheckBoxDrag \
         IsComponentMessageWindowShowLink IsComponentShow IsCursorIn IsExist IsExistParts \
         IsLayoutBoxReturn IsMotion IsPartsFlashEnd Load LoadBackScene PartsFunc \
         Parts_AddAddFilterToPartsConstructionProcess \
         Parts_AddCopyCutCGToPartsConstructionProcess \
         Parts_AddCopyTextToPartsConstructionProcess \
         Parts_AddCopyTextToPartsConstructionProcess2 Parts_AddCreateCGToProcess \
         Parts_AddCreatePixelOnlyToPartsConstructionProcess \
         Parts_AddCreateToPartsConstructionProcess Parts_AddDrawCutCGToPartsConstructionProcess \
         Parts_AddDrawLineToPartsConstructionProcess \
         Parts_AddDrawRectToPartsConstructionProcess \
         Parts_AddDrawTextToPartsConstructionProcess \
         Parts_AddDrawTextToPartsConstructionProcess2 \
         Parts_AddFillAMapToPartsConstructionProcess \
         Parts_AddFillAlphaColorToPartsConstructionProcess \
         Parts_AddFillGradationHorizonToPartsConstructionProcess \
         Parts_AddFillToPartsConstructionProcess \
         Parts_AddFillWithAlphaToPartsConstructionProcess \
         Parts_AddGrayFilterToPartsConstructionProcess \
         Parts_AddMulFilterToPartsConstructionProcess Parts_AddPartsText \
         Parts_BackPartsFlatBeginFrame Parts_BuildPartsConstructionProcess Parts_ChangeFlatCG \
         Parts_ClearPartsConstructionProcess Parts_CreateParts3DLayerPluginID \
         Parts_DeletePartsTopTextLine Parts_ExistsFlatFile Parts_GetInputState \
         Parts_GetOnCursorShowLinkPartsNumber Parts_GetParentPartsNumber \
         Parts_GetParts3DLayerPluginID Parts_GetPartsCGName Parts_GetPartsClickable \
         Parts_GetPartsDrag Parts_GetPartsFlatCurrentFrameNumber Parts_GetPartsFlatEndFrame \
         Parts_GetPartsHeight Parts_GetPartsPassCursor Parts_GetPartsUpperLeftPosX \
         Parts_GetPartsUpperLeftPosY Parts_GetPartsWidth Parts_GetSoundName \
         Parts_GetSoundNumber Parts_GoFramePartsFlat Parts_IsCursorIn Parts_IsPartsFlatEnd \
         Parts_ReleaseParts3DLayerPluginID Parts_SetClickable Parts_SetDrag Parts_SetFont \
         Parts_SetHGaugeCG Parts_SetHGaugeRate Parts_SetHGaugeSurfaceArea Parts_SetInputState \
         Parts_SetLoopCG Parts_SetLoopCGSurfaceArea Parts_SetNumeralCG Parts_SetNumeralFont \
         Parts_SetNumeralLength Parts_SetNumeralLinkedCGNumberWidthWidthList \
         Parts_SetNumeralNumber Parts_SetNumeralShowComma Parts_SetNumeralSpace \
         Parts_SetNumeralSurfaceArea Parts_SetOnCursorShowLinkPartsNumber \
         Parts_SetParentPartsNumber Parts_SetPartsCG Parts_SetPartsCGDetectionSize \
         Parts_SetPartsCGDetectionSurfaceArea Parts_SetPartsCGSurfaceArea \
         Parts_SetPartsConstructionSurfaceArea Parts_SetPartsFlat Parts_SetPartsFlatAndStop \
         Parts_SetPartsFlatSurfaceArea Parts_SetPartsFontBoldWeight Parts_SetPartsFontColor \
         Parts_SetPartsFontEdgeColor Parts_SetPartsFontEdgeWeight Parts_SetPartsFontSize \
         Parts_SetPartsFontType Parts_SetPartsPixelDecide Parts_SetPartsRectangleDetectionSize \
         Parts_SetPartsRectangleDetectionSurfaceArea Parts_SetPartsTextSurfaceArea \
         Parts_SetPassCursor Parts_SetResetTimerByChangeInputStatus Parts_SetSoundName \
         Parts_SetSoundNumber Parts_SetText Parts_SetTextCharSpace Parts_SetTextCharSpaceFloat \
         Parts_SetTextLineSpace Parts_SetTextScaleX Parts_SetTextSpaceScaleX \
         Parts_SetTextUseFloatCoordinates Parts_SetTextUseVerticalHinting Parts_SetTextXOffset \
         Parts_SetThumbnailMode Parts_SetThumbnailReductionSize Parts_SetVGaugeCG \
         Parts_SetVGaugeRate Parts_SetVGaugeSurfaceArea Parts_StartPartsFlat \
         Parts_StepPartsFlatFinalFrame Parts_StopPartsFlat PopMessage Release ReleaseActivity \
         ReleaseAll ReleaseAllParts ReleaseAllPartsWithoutSystem ReleaseAllWithoutSystem \
         ReleaseMessage ReleaseParts RemoveController Save SaveBackScene SaveWithoutHideParts \
         SeekEndMotion SetAddColor SetAlpha SetAlphaForBackScene SetButtonCGName \
         SetButtonClickSoundNumber SetButtonColor SetButtonDrag SetButtonEnable \
         SetButtonFlatName SetButtonFontProperty SetButtonOnCursorSoundNumber \
         SetButtonPixelDecide SetButtonSize SetButtonText SetCheckBoxCGName \
         SetCheckBoxClickSoundNumber SetCheckBoxColor SetCheckBoxDrag SetCheckBoxFlatName \
         SetCheckBoxFontProperty SetCheckBoxOnCursorSoundNumber SetCheckBoxSize SetCheckBoxText \
         SetClickMissSoundName SetClickMissSoundNumber SetClickable SetComponentAddColor \
         SetComponentAlpha SetComponentAlphaClipper SetComponentDrawFilter SetComponentMagX \
         SetComponentMagY SetComponentMargin SetComponentMessageWindowShowLink \
         SetComponentMipmap SetComponentMulColor SetComponentOriginPosMode SetComponentPos \
         SetComponentPosZ SetComponentRotateX SetComponentRotateY SetComponentRotateZ \
         SetComponentShow SetComponentSpeedupRateByMessageSkip SetComponentTextureFilterType \
         SetComponentType SetDelegateIndex SetFocus SetFont SetFontColorForBackScene \
         SetHGaugeCG SetHGaugeRate SetHGaugeSurfaceArea SetHScrollbarCGName \
         SetHScrollbarClickSoundNumber SetHScrollbarFlatName SetHScrollbarLeftWidth \
         SetHScrollbarMoveSizeByButton SetHScrollbarOnCursorSoundNumber SetHScrollbarRightWidth \
         SetHScrollbarScrollPos SetHScrollbarScrollRate SetHScrollbarSize \
         SetHScrollbarTotalSize SetHScrollbarViewSize SetInputState SetLayoutBoxAlign \
         SetLayoutBoxLayoutType SetLayoutBoxReturn SetLoopCG SetLoopCGSurfaceArea \
         SetMulColorForBackScene SetMultiplyColor SetNumeralCG SetNumeralFont SetNumeralLength \
         SetNumeralLinkedCGNumberWidthWidthList SetNumeralNumber SetNumeralShowComma \
         SetNumeralSpace SetNumeralSurfaceArea SetOnCursorShowLinkPartsNumber \
         SetParentPartsNumber SetPartsAlphaClipperPartsNumber SetPartsCG \
         SetPartsCGDetectionSize SetPartsCGDetectionSurfaceArea SetPartsCGSurfaceArea \
         SetPartsConstructionSurfaceArea SetPartsDrawFilter SetPartsFlash SetPartsFlashAndStop \
         SetPartsFlashSurfaceArea SetPartsFontBoldWeight SetPartsFontColor \
         SetPartsFontEdgeColor SetPartsFontEdgeWeight SetPartsFontSize SetPartsFontType \
         SetPartsGroupDecideClick SetPartsGroupDecideOnCursor SetPartsGroupNumber SetPartsMagX \
         SetPartsMagY SetPartsMessageWindowShowLink SetPartsOriginPosMode SetPartsPixelDecide \
         SetPartsRectangleDetectionSize SetPartsRectangleDetectionSurfaceArea SetPartsRotateX \
         SetPartsRotateY SetPartsRotateZ SetPartsTextSurfaceArea SetPassCursor SetPos \
         SetResetTimerByChangeInputStatus SetShow SetShowForBackScene SetSoundNumber \
         SetSpeedupRateByMessageSkip SetText SetTextCharSpace SetTextLineSpace SetThumbnailMode \
         SetThumbnailReductionSize SetVGaugeCG SetVGaugeRate SetVGaugeSurfaceArea \
         SetVScrollbarCGName SetVScrollbarClickSoundNumber SetVScrollbarDownHeight \
         SetVScrollbarFlatName SetVScrollbarMoveSizeByButton SetVScrollbarOnCursorSoundNumber \
         SetVScrollbarScrollPos SetVScrollbarScrollRate SetVScrollbarSize \
         SetVScrollbarTotalSize SetVScrollbarUpHeight SetVScrollbarViewSize SetZ \
         StartPartsFlash StepPartsFlashFinalFrame StopPartsFlash StopSoundWithoutSystemSound \
         Update UpdateComponent UpdateMotionTime",
    ),
    (
        "PassRegister",
        "ExistNumber ExistText RegistNumber RegistText SetFileName UnregistAll UnregistNumber \
         UnregistText",
    ),
    (
        "PastelChime2",
        "AdjustMovePos AutoDungeonE_Create DungeonDataExist DungeonDataFromSaveData \
         DungeonDataLoad DungeonDataSave DungeonDataToSaveData Field_CalcCamera Field_CalcMove \
         Field_CalcY Field_CheckLook Field_CheckObjectHit Field_ClearPlayerMoveQueue \
         Field_GetDoors Field_PickUpRoadShape Field_QuerySelectedDoorPlate \
         Field_QuerySelectedObjectPlate Field_SetSprite Field_UpdateDoorNamePlate \
         Field_UpdateDoors Field_UpdateEnemyPos Field_UpdateObjectAnime \
         Field_UpdateObjectNamePlate Field_UpdatePlayersUnit File_CreateDummy File_Delete \
         InitPastelChime2 JudgeHitWall LoadArray LoadStringArray SaveArray SaveStringArray \
         str_erase_found",
    ),
    ("PixelRestore", "Delete Draw Init Set"),
    ("PlayDemo", "Init"),
    ("PlayMovie", "Init IsPlay Load Play Release Stop"),
    (
        "ReignEngine",
        "BindPlugin BuildModel CalcInstanceHeightDetection CalcIntersectEyeVec CreateInstance \
         CreatePlugin FreeInstanceNextMotion GetBackCGBlendRate GetBackCGDestPosX \
         GetBackCGDestPosY GetBackCGMag GetBackCGName GetBackCGNum GetBackCGShow GetBloomMode \
         GetBumpMode GetCameraQuakeEffectFlag GetDebugInfoMode GetEffectFrameRange \
         GetEffectNumofObject GetEffectNumofObjectDamage GetEffectNumofObjectParticle \
         GetEffectNumofObjectPos GetEffectNumofObjectPosUnit GetEffectNumofObjectPosUnitParam \
         GetEffectNumofObjectPosUnitString GetEffectNumofObjectSize2 \
         GetEffectNumofObjectSizeType GetEffectNumofObjectSizeX GetEffectNumofObjectSizeXType \
         GetEffectNumofObjectSizeY GetEffectNumofObjectSizeYType GetEffectNumofObjectTexture \
         GetEffectObjectAlphaFadeInFrame GetEffectObjectAlphaFadeInTime \
         GetEffectObjectAlphaFadeOutFrame GetEffectObjectAlphaFadeOutTime \
         GetEffectObjectBlendType GetEffectObjectChildBeginSlope \
         GetEffectObjectChildCreateBeginFrame GetEffectObjectChildCreateEndFrame \
         GetEffectObjectChildEndSlope GetEffectObjectChildFrame GetEffectObjectChildLength \
         GetEffectObjectChildMoveDirType GetEffectObjectCurveLength GetEffectObjectDamage \
         GetEffectObjectDirType GetEffectObjectDraw GetEffectObjectFrame \
         GetEffectObjectFrameReferenceParam GetEffectObjectFrameReferenceType \
         GetEffectObjectMoveCurve GetEffectObjectMoveType GetEffectObjectName \
         GetEffectObjectOffsetX GetEffectObjectOffsetY GetEffectObjectPolygonName \
         GetEffectObjectPosUnitIndex GetEffectObjectPosUnitParam GetEffectObjectPosUnitString \
         GetEffectObjectPosUnitType GetEffectObjectSize GetEffectObjectSize2 \
         GetEffectObjectSizeType GetEffectObjectSizeX GetEffectObjectSizeXType \
         GetEffectObjectSizeY GetEffectObjectSizeYType GetEffectObjectStopFrame \
         GetEffectObjectTexture GetEffectObjectTextureAnimeFrame \
         GetEffectObjectTextureAnimeTime GetEffectObjectType GetEffectObjectUpVecType \
         GetEffectObjectXRevolutionAngle GetEffectObjectXRevolutionDistance \
         GetEffectObjectXRotationAngle GetEffectObjectYRevolutionAngle \
         GetEffectObjectYRevolutionDistance GetEffectObjectYRotationAngle \
         GetEffectObjectZRevolutionAngle GetEffectObjectZRevolutionDistance \
         GetEffectObjectZRotationAngle GetFogColor GetFogFar GetFogMode GetFogNear GetFogType \
         GetGlareMode GetGlobalAmbient GetHDRMode GetInstanceBoneIndex GetInstanceColumnAngle \
         GetInstanceColumnAngleB GetInstanceColumnAngleP GetInstanceColumnHeight \
         GetInstanceColumnPos GetInstanceColumnRadius GetInstanceDebugDrawShadowVolume \
         GetInstanceDraw GetInstanceDrawBackShadow GetInstanceDrawBump GetInstanceDrawColumn \
         GetInstanceDrawMakeShadow GetInstanceDrawShadow GetInstanceDrawType GetInstanceFPS \
         GetInstanceFresnelReflectRate GetInstanceInfoText GetInstanceMaterialInfoText \
         GetInstanceMaterialName GetInstanceMaterialParam GetInstanceMotionBlendPutTime \
         GetInstanceMotionFrame GetInstanceMotionState GetInstanceNumofMaterial \
         GetInstanceNumofPolygon GetInstancePointPos GetInstanceScaleX GetInstanceScaleY \
         GetInstanceScaleZ GetInstanceShadowVolumeBoneRadius GetInstanceSoftFogEdgeLength \
         GetInstanceSpecularReflectRate GetInstanceTarget GetInstanceTextureMemorySize \
         GetInstanceZBias GetLSBetaM GetLSBetaR GetLSDistance GetLSG GetLSLightColor \
         GetLSLightDir GetLSSunColor GetLightMapMode GetOptionAntiAliasing GetOptionWaitVSync \
         GetPixelShaderVersion GetPostEffectFilterCb GetPostEffectFilterCr GetPostEffectFilterY \
         GetRenderMode GetSSAOMode GetShaderDebugMode GetShaderPrecisionMode \
         GetShadowMapResolutionLevel GetShadowMode GetSoftFogEdgeMode GetSpecularMode \
         GetTextureFilterMode GetTextureResolutionLevel GetUsePower2Texture GetVertexBlendMode \
         GetVertexShaderVersion IsInstanceMotionBlend IsLoading LoadInstance LoadInstanceMotion \
         LoadInstanceNextMotion LoadLightScatteringSetting ReleaseInstance ReleasePlugin \
         SaveInstanceAddMaterialData SetBackCGBlendRate SetBackCGDestPos SetBackCGMag \
         SetBackCGName SetBackCGNum SetBackCGShow SetBloomMode SetBumpMode SetCameraAngle \
         SetCameraAngleB SetCameraAngleP SetCameraPos SetCameraQuakeEffectFlag SetDebugInfoMode \
         SetFogColor SetFogFar SetFogMode SetFogNear SetFogType SetGlareBrightnessParam \
         SetGlareMode SetGlobalAmbient SetHDRMode SetInstanceAlpha SetInstanceAmbient \
         SetInstanceAngle SetInstanceAngleB SetInstanceAngleP SetInstanceAttenuationFar \
         SetInstanceAttenuationNear SetInstanceColumnAngle SetInstanceColumnAngleB \
         SetInstanceColumnAngleP SetInstanceColumnHeight SetInstanceColumnPos \
         SetInstanceColumnRadius SetInstanceDebugDrawShadowVolume SetInstanceDiffuse \
         SetInstanceDraw SetInstanceDrawBackShadow SetInstanceDrawBump SetInstanceDrawColumn \
         SetInstanceDrawMakeShadow SetInstanceDrawShadow SetInstanceDrawType SetInstanceFPS \
         SetInstanceFresnelReflectRate SetInstanceGlobeDiffuse SetInstanceMaterialParam \
         SetInstanceMotionBlend SetInstanceMotionBlendPutTime SetInstanceMotionBlendRate \
         SetInstanceMotionFrame SetInstanceMotionFrameRange SetInstanceMotionLoopFrameRange \
         SetInstanceMotionState SetInstanceNextMotionFrame SetInstanceNextMotionFrameRange \
         SetInstanceNextMotionLoopFrameRange SetInstanceNextMotionState SetInstancePointPos \
         SetInstancePos SetInstanceScaleX SetInstanceScaleY SetInstanceScaleZ \
         SetInstanceShadowVolumeBoneRadius SetInstanceSoftFogEdgeLength SetInstanceSpecular \
         SetInstanceSpecularReflectRate SetInstanceTarget SetInstanceType SetInstanceVector \
         SetInstanceVertexPos SetInstanceZBias SetLSBetaM SetLSBetaR SetLSDistance SetLSG \
         SetLSLightColor SetLSLightDir SetLSSunColor SetLightMapMode SetOptionAntiAliasing \
         SetOptionWaitVSync SetPostEffectFilterCb SetPostEffectFilterCr SetPostEffectFilterY \
         SetProjection SetRenderMode SetSSAOMode SetSSAOParam SetShaderDebugMode \
         SetShaderPrecisionMode SetShadowBias SetShadowBox SetShadowMapLightDir \
         SetShadowMapLightLookPos SetShadowMapResolutionLevel SetShadowMapType SetShadowMode \
         SetSoftFogEdgeMode SetSpecularMode SetTextureFilterMode SetTextureResolutionLevel \
         SetUsePower2Texture SetVertexBlendMode SetViewport SwapInstanceMotion \
         TransInstanceLocalPosToWorldPosByBone UnbindPlugin",
    ),
    (
        "ReplaceText",
        "AddReplacement ReplaceText ReplaceTextExact WordExists",
    ),
    (
        "SACT2",
        "ADVLogList_AddNewLine ADVLogList_AddNewPage ADVLogList_AddText ADVLogList_AddVoice \
         ADVLogList_Clear ADVLogList_GetADVLogText ADVLogList_GetADVLogVoice \
         ADVLogList_GetNumofADVLog ADVLogList_GetNumofADVLogText ADVLogList_IsEnable \
         ADVLogList_Load ADVLogList_Save ADVLogList_SetEnable ADVSceneKeeper_AddADVScene \
         ADVSceneKeeper_Clear ADVSceneKeeper_GetADVScene ADVSceneKeeper_GetNumofADVScene \
         ADVSceneKeeper_Load ADVSceneKeeper_Save CG_BlendAMapBin CG_GetMetrics CG_IsExist \
         CG_RotateRGB CSV_CountColumns CSV_CountLines CSV_Get CSV_GetInt CSV_Load CSV_Realloc \
         CSV_Save CSV_SaveAs CSV_Set CSV_SetInt CharSpriteManager_Clear \
         CharSpriteManager_CreateHandle CharSpriteManager_Load CharSpriteManager_Rebuild \
         CharSpriteManager_ReleaseHandle CharSpriteManager_Save CharSprite_GetAlphaRate \
         CharSprite_GetChar CharSprite_Release CharSprite_SetAlphaRate CharSprite_SetChar \
         CharSprite_SetPos CharSprite_SetShow CharSprite_SetZ DX_GetUsePower2Texture \
         DX_SetUsePower2Texture Debug_GetFuncStack Debug_Pause Effect EffectSetMask \
         EffectSetMaskSP Error FFT_hanning_window FFT_rdft FPS_Get FPS_GetShow FPS_SetShow Fade \
         GAME_MSG_Get GAME_MSG_GetNumof GetBGMGroup GetBackVoiceGroup GetGimicSEGroup \
         GetGroupNum GetGroupNumFromFile GetGroupVolume GetLength GetLengthFromFile \
         GetLoopCount GetMainSurfaceNumber GetMasterGroup GetPos GetSEGroup GetScreenHeight \
         GetScreenWidth GetSoundFileName GetVoiceGroup Init IntToHankaku IntToZenkaku \
         IsExistFile IsExistID IsExistSeID IsFade IsPause IsPlay IsPlaySe JoypadQuake_Set \
         Joypad_ClearKeyDownFlag Joypad_GetAnalogStickStatus Joypad_GetDigitalStickStatus \
         Joypad_GetNumof Joypad_IsKeyDown KEY_GetState KeepPreviousView \
         KeepPreviousView_GetMode KeepPreviousView_SetMode Key_ClearFlag Key_ClearFlagNoCtrl \
         Key_ClearFlagOne Key_IsDown MillisecondsToSamples Mouse_ClearWheel Mouse_GetPos \
         Mouse_GetWheel Mouse_SetPos MultiSprite_BeginMove MultiSprite_BeginMoveWithAlpha \
         MultiSprite_CharSpriteProperty_SetBoldWeight MultiSprite_CharSpriteProperty_SetColor \
         MultiSprite_CharSpriteProperty_SetEdgeColor \
         MultiSprite_CharSpriteProperty_SetEdgeWeight MultiSprite_CharSpriteProperty_SetSize \
         MultiSprite_CharSpriteProperty_SetType MultiSprite_Decode MultiSprite_Encode \
         MultiSprite_EndAllMove MultiSprite_GetAlpha MultiSprite_GetCG \
         MultiSprite_GetMaxMoveTotalTime MultiSprite_GetPos MultiSprite_GetTransitionInfo \
         MultiSprite_Rebuild MultiSprite_ResetAllCG MultiSprite_ResetAllDefaultPos \
         MultiSprite_ResetDefaultPos MultiSprite_SetAllMoveCurrentTime \
         MultiSprite_SetAllShowMessageFrame MultiSprite_SetAlpha MultiSprite_SetCG \
         MultiSprite_SetCharSpace MultiSprite_SetDefaultPos MultiSprite_SetLinkedMessageFrame \
         MultiSprite_SetOriginPosMode MultiSprite_SetParentMessageFrameNum MultiSprite_SetPos \
         MultiSprite_SetText MultiSprite_SetTransitionInfo MultiSprite_SetZ \
         MultiSprite_UpdateView Music_AnalyzeSampleData Music_Fade Music_GetFormat \
         Music_GetLength Music_GetLoopCount Music_GetPos Music_GetSampleData \
         Music_GetSampleLength Music_GetSamplePos Music_IsExist Music_IsFade Music_IsPause \
         Music_IsPlay Music_MillisecondsToSamples Music_Pause Music_Play Music_Prepare \
         Music_Restart Music_Seek Music_SetLoopCount Music_SetLoopEndPos Music_SetLoopStartPos \
         Music_Stop Music_StopFade Music_Unprepare Pause Play PlaySe Prepare QUAKE_SET_CROSS \
         QUAKE_SET_ROTATION QuakeScreen Restart SP_Count SP_Create SP_CreateCopy \
         SP_CreateCustom SP_CreatePixelOnly SP_Delete SP_DeleteAll SP_Enum SP_ExistAlpha \
         SP_GetAMapValue SP_GetBlendRate SP_GetBrightness SP_GetDrawMethod SP_GetFontWidth \
         SP_GetHeight SP_GetMaxZ SP_GetPixelValue SP_GetPosX SP_GetPosY SP_GetShow \
         SP_GetSurfaceArea SP_GetTextCharSpace SP_GetTextHomeX SP_GetTextHomeY \
         SP_GetTextLineSpace SP_GetTextPosX SP_GetTextPosY SP_GetTextWidthFloat SP_GetUnuseNum \
         SP_GetWidth SP_GetZ SP_IsPtIn SP_IsPtInRect SP_IsSuspend SP_IsUsing SP_RenderView \
         SP_Resume SP_SaveCG SP_SetAddColor SP_SetBlendRate SP_SetBrightness SP_SetCG \
         SP_SetCG2X SP_SetCG2X_Nearest SP_SetCGFromFile SP_SetDashTextSprite SP_SetDrawMethod \
         SP_SetMultipleColor SP_SetPos SP_SetShow SP_SetSpriteTransformMode \
         SP_SetSpriteTransformPos SP_SetSurfaceArea SP_SetTextCharSpace SP_SetTextHome \
         SP_SetTextLineSpace SP_SetTextPos SP_SetTextSprite SP_SetTextSpriteBoldWeight \
         SP_SetTextSpriteColor SP_SetTextSpriteEdgeColor SP_SetTextSpriteEdgeWeight \
         SP_SetTextSpriteSize SP_SetTextSpriteType SP_SetX SP_SetY SP_SetZ SP_Suspend \
         SP_TextBackSpace SP_TextClear SP_TextCopy SP_TextDraw SP_TextHome SP_TextNewLine \
         SYSTEM_GetConfigFrameSkipWhileMessageSkip SYSTEM_GetConfigOverFrameRateSleep \
         SYSTEM_GetConfigSleepByInactiveWindow SYSTEM_GetInvalidateFrameSkipWhileMessageSkip \
         SYSTEM_GetReadMessageSkipping SYSTEM_IsResetOnce \
         SYSTEM_SetConfigFrameSkipWhileMessageSkip SYSTEM_SetConfigOverFrameRateSleep \
         SYSTEM_SetConfigSleepByInactiveWindow SYSTEM_SetInvalidateFrameSkipWhileMessageSkip \
         SYSTEM_SetReadMessageSkipping Seek SetGlobalFocus SetLoopCount SetSeParam \
         SetVolumeMixerBGMGroupNum SetVolumeMixerMasterGroupNum SetVolumeMixerSEGroupNum SetWP \
         SetWP_Color Sleep Sound_Fade Sound_GetDataLength Sound_GetGroupNum \
         Sound_GetGroupNumFromDataNum Sound_GetLength Sound_GetLoopCount Sound_GetPos \
         Sound_GetTimeLength Sound_GetUnuseChannel Sound_GetVolume Sound_IsExist Sound_IsFade \
         Sound_IsPlay Sound_Play Sound_Prepare Sound_PrepareFromFile Sound_ReverseLR \
         Sound_SetLoopCount Sound_Stop Sound_StopFade Sound_Unprepare Stop StopFade StopSe \
         StringPopFront System_GetDate System_GetTime TRANS_Begin TRANS_End TRANS_Update \
         Timer_Get Unprepare Update VIEW_GetMode VIEW_SetMode WP_GetSP \
         WP_SetSP",
    ),
    (
        "SealEngine",
        "BindPlugin BuildModel Calc2DDetection Calc2DDetectionHeight \
         Calc2DDetectionIntersectEyeVector CalcInstance2DDetection \
         CalcInstance2DDetectionHeight CalcInstanceHeightDetection CalcIntersectEyeVec \
         CalcPathFinderIntersectEyeVec CreateInstance CreateInstanceDebugBoneCollision \
         CreateInstanceDebugBoneList CreateInstancePathLineList CreatePlugin FindInstancePath \
         FindPath FreeInstanceNextMotion GetBackCGBlendRate GetBackCGDestPosX GetBackCGDestPosY \
         GetBackCGMag GetBackCGName GetBackCGNum GetBackCGShow GetBloomMode GetBumpMode \
         GetCameraAngle GetCameraAngleB GetCameraAngleP GetCameraPos GetCameraQuakeEffectFlag \
         GetCameraZVector GetDOF_F GetDOF_L GetDOF_f GetDebugInfoMode GetDrawDOF GetDrawOption \
         GetEdgeColor GetEdgeLength GetEdgeReductionRate GetEffectFrameRange \
         GetEffectNumofObject GetEffectNumofObjectDamage GetEffectNumofObjectParticle \
         GetEffectNumofObjectPos GetEffectNumofObjectPosUnit GetEffectNumofObjectPosUnitParam \
         GetEffectNumofObjectPosUnitString GetEffectNumofObjectSize2 \
         GetEffectNumofObjectSizeType GetEffectNumofObjectSizeX GetEffectNumofObjectSizeXType \
         GetEffectNumofObjectSizeY GetEffectNumofObjectSizeYType GetEffectNumofObjectTexture \
         GetEffectObjectAlphaFadeInFrame GetEffectObjectAlphaFadeInTime \
         GetEffectObjectAlphaFadeOutFrame GetEffectObjectAlphaFadeOutTime \
         GetEffectObjectBlendType GetEffectObjectChildBeginSlope \
         GetEffectObjectChildCreateBeginFrame GetEffectObjectChildCreateEndFrame \
         GetEffectObjectChildEndSlope GetEffectObjectChildFrame GetEffectObjectChildLength \
         GetEffectObjectChildMoveDirType GetEffectObjectCurveLength GetEffectObjectDamage \
         GetEffectObjectDirType GetEffectObjectDraw GetEffectObjectFrame \
         GetEffectObjectFrameReferenceParam GetEffectObjectFrameReferenceType \
         GetEffectObjectMoveCurve GetEffectObjectMoveType GetEffectObjectName \
         GetEffectObjectOffsetX GetEffectObjectOffsetY GetEffectObjectPolygonName \
         GetEffectObjectPosUnitIndex GetEffectObjectPosUnitParam GetEffectObjectPosUnitString \
         GetEffectObjectPosUnitType GetEffectObjectSize GetEffectObjectSize2 \
         GetEffectObjectSizeType GetEffectObjectSizeX GetEffectObjectSizeXType \
         GetEffectObjectSizeY GetEffectObjectSizeYType GetEffectObjectStopFrame \
         GetEffectObjectTexture GetEffectObjectTextureAnimeFrame \
         GetEffectObjectTextureAnimeTime GetEffectObjectType GetEffectObjectUpVecType \
         GetEffectObjectXRevolutionAngle GetEffectObjectXRevolutionDistance \
         GetEffectObjectXRotationAngle GetEffectObjectYRevolutionAngle \
         GetEffectObjectYRevolutionDistance GetEffectObjectYRotationAngle \
         GetEffectObjectZRevolutionAngle GetEffectObjectZRevolutionDistance \
         GetEffectObjectZRotationAngle GetFogColor GetFogFar GetFogMode GetFogNear GetFogType \
         GetGlareMode GetGlobalAmbient GetHDRMode GetInstanceAlpha GetInstanceAmbient \
         GetInstanceAngle GetInstanceAngleB GetInstanceAngleP GetInstanceBoneIndex \
         GetInstanceBoneName GetInstanceBoneParentIndex GetInstanceCircleShadowRadius \
         GetInstanceColumnAngle GetInstanceColumnAngleB GetInstanceColumnAngleP \
         GetInstanceColumnHeight GetInstanceColumnPos GetInstanceColumnRadius \
         GetInstanceDebugDrawShadowVolume GetInstanceDiffuse GetInstanceDraw \
         GetInstanceDrawBackShadow GetInstanceDrawBump GetInstanceDrawColumn \
         GetInstanceDrawMakeShadow GetInstanceDrawParam GetInstanceDrawShadow \
         GetInstanceDrawType GetInstanceFPS GetInstanceFresnelReflectRate \
         GetInstanceGrayscaleRate GetInstanceInfoText GetInstanceMaterialInfoText \
         GetInstanceMaterialName GetInstanceMaterialParam GetInstanceMeshMaterialID \
         GetInstanceMeshMaterialIndex GetInstanceMeshName GetInstanceMeshNumofPolygon \
         GetInstanceMotionBlendPutTime GetInstanceMotionFrame GetInstanceMotionState \
         GetInstanceName GetInstanceNumofBone GetInstanceNumofMaterial GetInstanceNumofMesh \
         GetInstanceNumofNormal GetInstanceNumofPolygon GetInstanceNumofVertex \
         GetInstancePathLine GetInstancePointPos GetInstancePos GetInstanceScaleX \
         GetInstanceScaleY GetInstanceScaleZ GetInstanceShadowVolumeBoneRadius \
         GetInstanceSoftFogEdgeLength GetInstanceSpecularReflectRate GetInstanceTarget \
         GetInstanceTextureMemorySize GetInstanceZBias GetLSBetaM GetLSBetaR GetLSDistance \
         GetLSG GetLSLightColor GetLSLightDir GetLSSunColor GetLightMapMode GetLightParam \
         GetNumofInstance GetNumofPlugin GetOptimizedPathLine GetOptionAntiAliasing \
         GetOptionWaitVSync GetPathLine GetPixelShaderVersion GetPostEffectFilterCb \
         GetPostEffectFilterCr GetPostEffectFilterY GetRenderMode GetSSAOMode \
         GetShaderDebugMode GetShaderPrecisionMode GetShadowMapResolutionLevel GetShadowMode \
         GetSoftFogEdgeMode GetSpecularMode GetTextureFilterMode GetTextureResolutionLevel \
         GetUsePower2Texture GetVertexBlendMode GetVertexShaderVersion IsExistInstanceData \
         IsExistInstanceMotion IsExistPlugin IsInstanceMeshAlphaBlending IsInstanceMotionBlend \
         IsInstanceUseMagSpeed IsLoading IsSuspend IsThreadLoadingMode LoadInstance \
         LoadInstanceLightParam LoadInstanceMotion LoadInstanceNextMotion \
         LoadLightScatteringSetting OptimizeInstancePathLine ReleaseInstance ReleasePlugin \
         ResetLightParam Resume SaveInstance SaveInstanceAddMaterialData SetBackCGBlendRate \
         SetBackCGDestPos SetBackCGMag SetBackCGName SetBackCGNum SetBackCGShow SetBloomMode \
         SetBumpMode SetCameraAngle SetCameraAngleB SetCameraAngleP SetCameraPos \
         SetCameraQuakeEffectFlag SetDOF_F SetDOF_L SetDOF_f SetDebugInfoMode SetDrawDOF \
         SetDrawOption SetEdgeColor SetEdgeLength SetEdgeReductionRate SetFogColor SetFogFar \
         SetFogMode SetFogNear SetFogType SetGlareBrightnessParam SetGlareMode SetGlobalAmbient \
         SetHDRMode SetInstanceAlpha SetInstanceAmbient SetInstanceAngle SetInstanceAngleB \
         SetInstanceAngleP SetInstanceAttenuationFar SetInstanceAttenuationNear \
         SetInstanceCircleShadowRadius SetInstanceColumnAngle SetInstanceColumnAngleB \
         SetInstanceColumnAngleP SetInstanceColumnHeight SetInstanceColumnPos \
         SetInstanceColumnRadius SetInstanceDebugDrawShadowVolume SetInstanceDiffuse \
         SetInstanceDraw SetInstanceDrawBackShadow SetInstanceDrawBump SetInstanceDrawColumn \
         SetInstanceDrawMakeShadow SetInstanceDrawParam SetInstanceDrawShadow \
         SetInstanceDrawType SetInstanceFPS SetInstanceFresnelReflectRate \
         SetInstanceGlobeDiffuse SetInstanceGrayscaleRate SetInstanceMaterialParam \
         SetInstanceMeshShow SetInstanceMotionBlend SetInstanceMotionBlendPutTime \
         SetInstanceMotionBlendRate SetInstanceMotionFrame SetInstanceMotionFrameRange \
         SetInstanceMotionLoopFrameRange SetInstanceMotionState SetInstanceNextMotionFrame \
         SetInstanceNextMotionFrameRange SetInstanceNextMotionLoopFrameRange \
         SetInstanceNextMotionState SetInstancePointPos SetInstancePos SetInstanceScaleX \
         SetInstanceScaleY SetInstanceScaleZ SetInstanceShadowVolumeBoneRadius \
         SetInstanceSoftFogEdgeLength SetInstanceSpecular SetInstanceSpecularReflectRate \
         SetInstanceTarget SetInstanceType SetInstanceUseMagSpeed SetInstanceVector \
         SetInstanceVertexPos SetInstanceVertexUV SetInstanceZBias SetLSBetaM SetLSBetaR \
         SetLSDistance SetLSG SetLSLightColor SetLSLightDir SetLSSunColor SetLightMapMode \
         SetLightParam SetMagSpeed SetOptionAntiAliasing SetOptionWaitVSync \
         SetPostEffectFilterCb SetPostEffectFilterCr SetPostEffectFilterY SetProjection \
         SetRenderMode SetSSAOMode SetSSAOParam SetShaderDebugMode SetShaderPrecisionMode \
         SetShadowBias SetShadowBox SetShadowMapLightDir SetShadowMapLightLookPos \
         SetShadowMapResolutionLevel SetShadowMapType SetShadowMode SetShadowRate \
         SetSoftFogEdgeMode SetSpecularMode SetTextureFilterMode SetTextureResolutionLevel \
         SetThreadLoadingMode SetUsePower2Texture SetVertexBlendMode SetViewport \
         StoreInstanceLightParam Suspend SwapInstanceMotion \
         TransInstanceLocalPosToWorldPosByBone TransformPosToViewPos UnbindPlugin",
    ),
    (
        "SengokuRanceFont",
        "GetActualFontSize GetActualFontSizeRoundDown GetTextWidth SP_ClearState \
         SP_GetBoldWidth SP_GetEdgeColor SP_GetEdgeWidth SP_GetFontColor SP_GetFontSize \
         SP_GetFontType SP_GetReduceDescender SP_GetScaleX SP_GetSpaceScaleX \
         SP_GetTextCharSpace SP_GetTextHomeX SP_GetTextHomeY SP_GetTextLastCharCode \
         SP_GetTextLineSpace SP_GetTextPosX SP_GetTextPosY SP_SetBoldWidth SP_SetEdgeColor \
         SP_SetEdgeWidth SP_SetFontColor SP_SetFontSize SP_SetFontType SP_SetReduceDescender \
         SP_SetScaleX SP_SetSpaceScaleX SP_SetTextCharSpace SP_SetTextHome \
         SP_SetTextLastCharCode SP_SetTextLineSpace SP_SetTextMetricsClassic SP_SetTextPos \
         SP_SetTextStyle SP_TextClear SP_TextCopy SP_TextDraw SP_TextDrawClassic \
         SP_TextDrawPreload SP_TextHome SP_TextNewLine SetBoldWidth SetCharacterSpacing \
         SetEdgeColor SetEdgeWidth SetFontColor SetFontSize SetFontType SetReduceDescender \
         SetScaleX SetSpaceScaleX SetTextPos SetTextX SetTextY",
    ),
    ("Sound2ex", "PreloadSound"),
    (
        "SoundFilePlayer",
        "BeginFadeVolume GetDuration GetPosition IsFadeVolume IsPlay Load Play Release Stop \
         StopFadeVolume Update",
    ),
    ("SteamAdapter", "GetAppID Init"),
    ("StretchHelper", "SetInternalResolution"),
    (
        "SystemService",
        "AddURLMenu ChangeFullScreen ChangeNormalScreen GetCPUInfo GetDate GetGameFolderPath \
         GetGameName GetGameVersion GetMemoryInfo GetMixerDefaultVolume GetMixerMute \
         GetMixerName GetMixerNumof GetMixerVolume GetMouseCursorConfig GetOSInfo GetScreenInfo \
         GetTime GetViewHeight GetViewWidth GetWindowSetting InitMainWindowPosAndSize \
         IsExistPlayingManual IsExistSystemMessage IsFullScreen IsResetOnce \
         MoveMouseCursorPosImmediately OpenPlayingManual RestrainScreensaver \
         SetAntiAliasingMode SetHideMouseCursorByGame SetMixerMute SetMixerName SetMixerVolume \
         SetMouseCursorConfig SetUsePower2Texture SetWindowSetting UpdateView",
    ),
    (
        "SystemServiceEx",
        "GetOverlayActive GetOverlayPresent SetWaitVSync",
    ),
    (
        "TapirEngine",
        "BindPlugin BuildModel CalcInstance2DDetection CalcInstance2DDetectionHeight \
         CalcInstanceHeightDetection CalcIntersectEyeVec CalcPathFinderIntersectEyeVec \
         CreateInstance CreateInstancePathLineList CreatePlugin FindInstancePath \
         FreeInstanceNextMotion GetBackCGBlendRate GetBackCGDestPosX GetBackCGDestPosY \
         GetBackCGMag GetBackCGName GetBackCGNum GetBackCGShow GetBloomMode GetBumpMode \
         GetCameraQuakeEffectFlag GetDebugInfoMode GetDrawOption GetEffectFrameRange \
         GetEffectNumofObject GetEffectNumofObjectDamage GetEffectNumofObjectParticle \
         GetEffectNumofObjectPos GetEffectNumofObjectPosUnit GetEffectNumofObjectPosUnitParam \
         GetEffectNumofObjectPosUnitString GetEffectNumofObjectSize2 \
         GetEffectNumofObjectSizeType GetEffectNumofObjectSizeX GetEffectNumofObjectSizeXType \
         GetEffectNumofObjectSizeY GetEffectNumofObjectSizeYType GetEffectNumofObjectTexture \
         GetEffectObjectAlphaFadeInFrame GetEffectObjectAlphaFadeInTime \
         GetEffectObjectAlphaFadeOutFrame GetEffectObjectAlphaFadeOutTime \
         GetEffectObjectBlendType GetEffectObjectChildBeginSlope \
         GetEffectObjectChildCreateBeginFrame GetEffectObjectChildCreateEndFrame \
         GetEffectObjectChildEndSlope GetEffectObjectChildFrame GetEffectObjectChildLength \
         GetEffectObjectChildMoveDirType GetEffectObjectCurveLength GetEffectObjectDamage \
         GetEffectObjectDirType GetEffectObjectDraw GetEffectObjectFrame \
         GetEffectObjectFrameReferenceParam GetEffectObjectFrameReferenceType \
         GetEffectObjectMoveCurve GetEffectObjectMoveType GetEffectObjectName \
         GetEffectObjectOffsetX GetEffectObjectOffsetY GetEffectObjectPolygonName \
         GetEffectObjectPosUnitIndex GetEffectObjectPosUnitParam GetEffectObjectPosUnitString \
         GetEffectObjectPosUnitType GetEffectObjectSize GetEffectObjectSize2 \
         GetEffectObjectSizeType GetEffectObjectSizeX GetEffectObjectSizeXType \
         GetEffectObjectSizeY GetEffectObjectSizeYType GetEffectObjectStopFrame \
         GetEffectObjectTexture GetEffectObjectTextureAnimeFrame \
         GetEffectObjectTextureAnimeTime GetEffectObjectType GetEffectObjectUpVecType \
         GetEffectObjectXRevolutionAngle GetEffectObjectXRevolutionDistance \
         GetEffectObjectXRotationAngle GetEffectObjectYRevolutionAngle \
         GetEffectObjectYRevolutionDistance GetEffectObjectYRotationAngle \
         GetEffectObjectZRevolutionAngle GetEffectObjectZRevolutionDistance \
         GetEffectObjectZRotationAngle GetFogColor GetFogFar GetFogMode GetFogNear GetFogType \
         GetGlareMode GetGlobalAmbient GetHDRMode GetInstanceBoneIndex GetInstanceColumnAngle \
         GetInstanceColumnAngleB GetInstanceColumnAngleP GetInstanceColumnHeight \
         GetInstanceColumnPos GetInstanceColumnRadius GetInstanceDebugDrawShadowVolume \
         GetInstanceDraw GetInstanceDrawBackShadow GetInstanceDrawBump GetInstanceDrawColumn \
         GetInstanceDrawMakeShadow GetInstanceDrawParam GetInstanceDrawShadow \
         GetInstanceDrawType GetInstanceFPS GetInstanceFresnelReflectRate GetInstanceInfoText \
         GetInstanceMaterialInfoText GetInstanceMaterialName GetInstanceMaterialParam \
         GetInstanceMotionBlendPutTime GetInstanceMotionFrame GetInstanceMotionState \
         GetInstanceNumofMaterial GetInstanceNumofPolygon GetInstancePathLine \
         GetInstancePointPos GetInstanceScaleX GetInstanceScaleY GetInstanceScaleZ \
         GetInstanceShadowVolumeBoneRadius GetInstanceSoftFogEdgeLength \
         GetInstanceSpecularReflectRate GetInstanceTarget GetInstanceTextureMemorySize \
         GetInstanceZBias GetLSBetaM GetLSBetaR GetLSDistance GetLSG GetLSLightColor \
         GetLSLightDir GetLSSunColor GetLightMapMode GetNumofInstance GetNumofPlugin \
         GetOptionAntiAliasing GetOptionWaitVSync GetPixelShaderVersion GetPostEffectFilterCb \
         GetPostEffectFilterCr GetPostEffectFilterY GetRenderMode GetSSAOMode \
         GetShaderDebugMode GetShaderPrecisionMode GetShadowMapResolutionLevel GetShadowMode \
         GetSoftFogEdgeMode GetSpecularMode GetTextureFilterMode GetTextureResolutionLevel \
         GetUsePower2Texture GetVertexBlendMode GetVertexShaderVersion IsExistPlugin \
         IsInstanceMotionBlend IsLoading IsSuspend LoadInstance LoadInstanceMotion \
         LoadInstanceNextMotion LoadLightScatteringSetting OptimizeInstancePathLine \
         ReleaseInstance ReleasePlugin Resume SaveInstanceAddMaterialData SetBackCGBlendRate \
         SetBackCGDestPos SetBackCGMag SetBackCGName SetBackCGNum SetBackCGShow SetBloomMode \
         SetBumpMode SetCameraAngle SetCameraAngleB SetCameraAngleP SetCameraPos \
         SetCameraQuakeEffectFlag SetDebugInfoMode SetDrawOption SetFogColor SetFogFar \
         SetFogMode SetFogNear SetFogType SetGlareBrightnessParam SetGlareMode SetGlobalAmbient \
         SetHDRMode SetInstanceAlpha SetInstanceAmbient SetInstanceAngle SetInstanceAngleB \
         SetInstanceAngleP SetInstanceAttenuationFar SetInstanceAttenuationNear \
         SetInstanceColumnAngle SetInstanceColumnAngleB SetInstanceColumnAngleP \
         SetInstanceColumnHeight SetInstanceColumnPos SetInstanceColumnRadius \
         SetInstanceDebugDrawShadowVolume SetInstanceDiffuse SetInstanceDraw \
         SetInstanceDrawBackShadow SetInstanceDrawBump SetInstanceDrawColumn \
         SetInstanceDrawMakeShadow SetInstanceDrawParam SetInstanceDrawShadow \
         SetInstanceDrawType SetInstanceFPS SetInstanceFresnelReflectRate \
         SetInstanceGlobeDiffuse SetInstanceMaterialParam SetInstanceMeshShow \
         SetInstanceMotionBlend SetInstanceMotionBlendPutTime SetInstanceMotionBlendRate \
         SetInstanceMotionFrame SetInstanceMotionFrameRange SetInstanceMotionLoopFrameRange \
         SetInstanceMotionState SetInstanceNextMotionFrame SetInstanceNextMotionFrameRange \
         SetInstanceNextMotionLoopFrameRange SetInstanceNextMotionState SetInstancePointPos \
         SetInstancePos SetInstanceScaleX SetInstanceScaleY SetInstanceScaleZ \
         SetInstanceShadowVolumeBoneRadius SetInstanceSoftFogEdgeLength SetInstanceSpecular \
         SetInstanceSpecularReflectRate SetInstanceTarget SetInstanceType SetInstanceVector \
         SetInstanceVertexPos SetInstanceZBias SetLSBetaM SetLSBetaR SetLSDistance SetLSG \
         SetLSLightColor SetLSLightDir SetLSSunColor SetLightMapMode SetOptionAntiAliasing \
         SetOptionWaitVSync SetPostEffectFilterCb SetPostEffectFilterCr SetPostEffectFilterY \
         SetProjection SetRenderMode SetSSAOMode SetSSAOParam SetShaderDebugMode \
         SetShaderPrecisionMode SetShadowBias SetShadowBox SetShadowMapLightDir \
         SetShadowMapLightLookPos SetShadowMapResolutionLevel SetShadowMapType SetShadowMode \
         SetSoftFogEdgeMode SetSpecularMode SetTextureFilterMode SetTextureResolutionLevel \
         SetThreadLoadingMode SetUsePower2Texture SetVertexBlendMode SetViewport Suspend \
         SwapInstanceMotion TransInstanceLocalPosToWorldPosByBone UnbindPlugin",
    ),
    ("Timer", "Get GetDayTime Init Wait"),
    (
        "Toushin3Loader",
        "GetBillboardInfo GetBillboardInfoCount GetByte GetFloat GetInt GetMapInfo \
         GetMapInfoCount GetObjectInfo GetObjectInfoCount GetString LoadBillboardInfo \
         LoadMapData LoadMapInfo LoadMapSound LoadObjectInfo UnloadBillboardInfo UnloadMapData \
         UnloadMapInfo UnloadMapSound UnloadObjectInfo",
    ),
    (
        "VSFile",
        "Close OpenForRead OpenForWrite ReadByte ReadFloat ReadInt ReadString WriteByte \
         WriteFloat WriteInt WriteString",
    ),
    ("ValueEncryption", "Get Set"),
    (
        "vmAnime",
        "Close Draw EnumHandle New Open Release SetInterval SetPos SetWave",
    ),
    (
        "vmArray",
        "AddArray AddNum AndArray AndEquNum AndHighNum AndLowNum AndNotNum AndNum AndRangeNum \
         AroundHexa AroundRect ChangeEquNum ChangeHighNum ChangeLowNum ChangeNotNum \
         ChangeRangeNum ConvertRectSide CopyHexaToHexa CopyRectToRect DivArray DivNum \
         EnumEquNum EnumHighNum EnumLowNum EnumNotNum EnumRangeNum GrepEquNum GrepHighNum \
         GrepHighOrder GrepLowNum GrepLowOrder GrepNotNum GrepRangeNum MaxArray MaxNum MinArray \
         MinNum MulArray MulNum OrArray OrEquNum OrHighNum OrLowNum OrNotNum OrNum OrRangeNum \
         PaintHexa PaintRect SetEquNum SetHighNum SetLowNum SetNotNum SetRangeNum SubArray \
         SubNum XorArray XorNum",
    ),
    ("vmCG", "Exist Load New SetType Trans Unload"),
    (
        "vmChrLoader",
        "Exist GetID GetMemory GetMsg GetName GetStatus Init MemoryToSurface ReleaseMemory",
    ),
    ("vmCursor", "GetPos Init SetPos"),
    ("vmDalkGaiden", "GrepEnemyIndex Init PutFullMap"),
    (
        "vmData",
        "EnumHandle Exist Load New ReadArrayChar ReadArrayInt ReadArrayShort ReadArrayString \
         Release SeekChar SeekFloat SeekInt SeekShort SeekString SetType Unload",
    ),
    ("vmDialog", "Init MsgBox"),
    (
        "vmDrawGauge",
        "Close Draw EnumHandle GetSurface New Open Release",
    ),
    (
        "vmDrawMsg",
        "AddMsg Close Draw EnumHandle GetNumofSurface GetSurface New Open Release RenewalRect",
    ),
    (
        "vmDrawNumber",
        "Close Draw EnumHandle GetSurface New Open Release SetSign",
    ),
    (
        "vmFile",
        "Close Copy Decode Delete Encode EnumHandle Find MakeDirectory Open ReadArrayChar \
         ReadArrayFloat ReadArrayInt ReadArrayShort ReadArrayString ReadArrayStruct ReadStruct \
         SeekChar SeekFloat SeekInt SeekShort SeekString WriteArrayChar WriteArrayFloat \
         WriteArrayInt WriteArrayString WriteArrayStruct WriteStruct",
    ),
    (
        "vmGraph",
        "AddDA_DAxSA BlendAddSatur BlendAlphaMap BlendScreen Copy CopyAlphaMap CopyPixelMap \
         CopySprite CopyStretch EffectCopy Fill FillAlphaColor FillAlphaMap FillPixelMap \
         GetMainSurface Init SetClickCancel SubDA_DAxSA Update",
    ),
    ("vmGraphQuake", "SetAmpX SetAmpY SetMode"),
    ("vmKey", "Close EnumHandle Get GetWheelCount Init Open Set"),
    (
        "vmMapLoader",
        "Exist GetBaseCG GetFigure GetGoldNum GetHeight GetID GetItemNum GetLevel \
         GetNumofBaseCG GetTurnNum GetWidth Init IsMove New Release",
    ),
    (
        "vmMsgLog",
        "Close EnumHandle Get Init MsgNumToString Open Set",
    ),
    (
        "vmMsgSkip",
        "Close EnumHandle GetEnable GetState Init Open Query SetEnable SetState",
    ),
    (
        "vmMusic",
        "Fade GetLength GetPos Init IsFade IsPlay Play Prepare Stop StopFade",
    ),
    (
        "vmSound",
        "Init IsPlay Load LoadMemory Play RingPlay SetType Unload",
    ),
    (
        "vmSprite",
        "AddRect Close Draw DrawEffect EnumHandle FindPos GetCurrent GetFind GetHeight GetID \
         GetLayer GetShow GetSurface GetType GetWidth GetX GetY New Open Release Reopen \
         ResetAnime ResetChildSurface SetAnime SetChildSurface SetCurrent SetCurrentArray1 \
         SetCurrentArray2 SetFind SetID SetLayer SetPos SetRenewal SetShow SetShowArray1 \
         SetShowArray2",
    ),
    (
        "vmString",
        "GetLength GetLengthA GetString IntToString IntToStringA IntToStringEx IntToStringExA \
         StringToInt",
    ),
    (
        "vmSurface",
        "Create CreateAlphaMap CreatePixelMap Delete EnumHandle ExistAlpha ExistPixel GetHeight \
         GetWidth New Release",
    ),
    (
        "vmSystem",
        "AddURLMenu CurrentTime Init OpenWeb Reset Shutdown",
    ),
    ("vmTimer", "Close EnumHandle Get Init Open Pass Set Wait"),
];
