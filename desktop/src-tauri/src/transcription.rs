//! Whole-recording canonical transcription. No audio files or content logging.
use tokio::sync::Semaphore;

const MAX_AUDIO_BYTES: usize = 25_000_000;
const BOUNDARY: &str = "yapyap-wav-boundary";
/// A new dictation may finish while an earlier one is still uploading.
static REQUESTS: Semaphore = Semaphore::const_new(3);

// Provider-independent transport seam for deterministic probes and later providers.
/// `hints` are asked for once nothing slow is left before the request.
trait FinalSTT {
    fn transcribe(
        &self,
        audio: &[u8],
        hints: &dyn Fn() -> crate::personalization::Hints,
    ) -> Result<String, String>;
}

struct OpenAiFinalSTT;
impl FinalSTT for OpenAiFinalSTT {
    fn transcribe(
        &self,
        audio: &[u8],
        hints: &dyn Fn() -> crate::personalization::Hints,
    ) -> Result<String, String> {
        // Reading the key can wait on the system, so the hints come after it:
        // screen words switched off meanwhile are then left out.
        let response = crate::credentials::with_api_key(|key| {
            let body = multipart_with(audio, &hints())?;
            crate::openai::request(
                key,
                "POST",
                "/v1/audio/transcriptions",
                &body,
                Some(&format!("multipart/form-data; boundary={BOUNDARY}")),
                transcription_status,
                true,
            )
        })?;
        parse_transcript(&response)
    }
}

fn validate_audio(audio: &[u8]) -> Result<(), String> {
    if audio.len() > MAX_AUDIO_BYTES {
        return Err("transcription_audio_too_large".into());
    }
    // Only accept the PCM16 mono WAV produced by our capture encoder.
    if audio.len() <= 44
        || &audio[..4] != b"RIFF"
        || &audio[8..16] != b"WAVEfmt "
        || &audio[36..40] != b"data"
        || u32::from_le_bytes(audio[16..20].try_into().unwrap()) != 16
        || u16::from_le_bytes(audio[20..22].try_into().unwrap()) != 1
        || u16::from_le_bytes(audio[22..24].try_into().unwrap()) != 1
        || u16::from_le_bytes(audio[34..36].try_into().unwrap()) != 16
        || u32::from_le_bytes(audio[40..44].try_into().unwrap()) as usize != audio.len() - 44
        || u32::from_le_bytes(audio[4..8].try_into().unwrap()) as usize != audio.len() - 8
        || (audio.len() - 44) % 2 != 0
    {
        return Err("transcription_audio_invalid".into());
    }
    let rate = u32::from_le_bytes(audio[24..28].try_into().unwrap());
    if !(8_000..=192_000).contains(&rate)
        || u16::from_le_bytes(audio[32..34].try_into().unwrap()) != 2
        || u32::from_le_bytes(audio[28..32].try_into().unwrap()) != rate * 2
    {
        return Err("transcription_audio_invalid".into());
    }
    Ok(())
}

fn multipart_with(audio: &[u8], hints: &crate::personalization::Hints) -> Result<Vec<u8>, String> {
    validate_audio(audio)?;
    // PCM bytes can contain any byte sequence: reject a delimiter collision.
    if audio
        .windows(BOUNDARY.len())
        .any(|window| window == BOUNDARY.as_bytes())
    {
        return Err("transcription_audio_invalid".into());
    }
    let model = crate::models::FINAL_STT;
    let mut fields = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n\
         --{BOUNDARY}\r\nContent-Disposition: form-data; name=\"response_format\"\r\n\r\njson\r\n"
    );
    // Personal hints are single-line text without the boundary; skip any that
    // could break the form rather than fail the transcription.
    let safe = |text: &str| !text.contains(BOUNDARY) && !text.contains(['\r', '\n']);
    if let Some(prompt) = hints.prompt.as_deref().filter(|p| safe(p)) {
        fields.push_str(&format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\n{prompt}\r\n"
        ));
    }
    for keyword in hints.keywords.iter().filter(|k| safe(k)) {
        fields.push_str(&format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"keywords[]\"\r\n\r\n{keyword}\r\n"
        ));
    }
    fields.push_str(&format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"recording.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    ));
    let mut body = fields.into_bytes();
    body.extend_from_slice(audio);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    Ok(body)
}

fn transcription_status(status: u32) -> Result<(), String> {
    let code = match status {
        200 => return Ok(()),
        401 => "transcription_unauthorized",
        403 => "transcription_forbidden",
        404 => "transcription_model_unavailable",
        413 => "transcription_audio_too_large",
        429 => "transcription_rate_limited",
        500..=599 => "transcription_provider_unavailable",
        300..=399 => "transcription_redirect",
        _ => "transcription_unexpected_response",
    };
    Err(code.into())
}

fn parse_transcript(response: &[u8]) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_slice(response)
        .map_err(|_| "transcription_response_invalid".to_string())?;
    let text = value
        .get("text")
        .and_then(|text| text.as_str())
        .ok_or_else(|| "transcription_response_invalid".to_string())?;
    // Clipboard insertion/Copy cannot transport an embedded NUL. Reject it
    // before canonical success so the UI retains the original audio for retry.
    if text.contains('\0') {
        return Err("transcription_response_invalid".into());
    }
    if text.trim().is_empty() {
        return Err("transcription_empty".into());
    }
    Ok(text.to_owned())
}

fn finalize(
    audio: &[u8],
    provider: &impl FinalSTT,
    profile: &str,
    session_id: Option<&str>,
) -> Result<String, String> {
    validate_audio(audio)?;
    provider.transcribe(audio, &|| {
        crate::personalization::hints_for_dictation(profile, session_id)
    })
}

#[tauri::command]
pub async fn transcribe_recording(request: tauri::ipc::Request<'_>) -> Result<String, String> {
    let audio = match request.body() {
        tauri::ipc::InvokeBody::Raw(audio) => {
            validate_audio(audio)?;
            audio.clone()
        }
        _ => return Err("transcription_audio_invalid".into()),
    };
    let profile = request
        .headers()
        .get("x-dictation-profile")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("general")
        .to_owned();
    let session_id = request
        .headers()
        .get("x-dictation-session")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let permit = REQUESTS
        .try_acquire()
        .map_err(|_| "transcription_busy".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        finalize(&audio, &OpenAiFinalSTT, &profile, session_id.as_deref())
    })
    .await
    .map_err(|_| "transcription_operation_failed".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav() -> Vec<u8> {
        let mut audio = vec![0; 48];
        audio[..4].copy_from_slice(b"RIFF");
        audio[4..8].copy_from_slice(&40u32.to_le_bytes());
        audio[8..16].copy_from_slice(b"WAVEfmt ");
        audio[16..20].copy_from_slice(&16u32.to_le_bytes());
        audio[20..22].copy_from_slice(&1u16.to_le_bytes());
        audio[22..24].copy_from_slice(&1u16.to_le_bytes());
        audio[24..28].copy_from_slice(&48_000u32.to_le_bytes());
        audio[28..32].copy_from_slice(&96_000u32.to_le_bytes());
        audio[32..34].copy_from_slice(&2u16.to_le_bytes());
        audio[34..36].copy_from_slice(&16u16.to_le_bytes());
        audio[36..40].copy_from_slice(b"data");
        audio[40..44].copy_from_slice(&4u32.to_le_bytes());
        audio
    }

    #[test]
    fn multipart_preserves_wav_bytes_and_declares_model_and_format() {
        let audio = wav();
        let body = multipart_with(&audio, &Default::default()).unwrap();
        assert!(body.windows(audio.len()).any(|window| window == audio));
        let header = String::from_utf8_lossy(&body);
        assert!(header.contains(&format!(
            "name=\"model\"\r\n\r\n{}\r\n",
            crate::models::FINAL_STT
        )));
        assert!(header.contains("filename=\"recording.wav\"\r\nContent-Type: audio/wav"));
        assert!(body.ends_with(format!("\r\n--{BOUNDARY}--\r\n").as_bytes()));
    }

    #[test]
    fn multipart_adds_prompt_and_each_keyword_as_form_fields() {
        let hints = crate::personalization::Hints {
            prompt: Some("Dictation into a code editor.".into()),
            keywords: vec!["YapYap".into(), "Tauri".into(), format!("x{BOUNDARY}")],
        };
        let body = multipart_with(&wav(), &hints).unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"prompt\"\r\n\r\nDictation into a code editor.\r\n"));
        assert!(text.contains("name=\"keywords[]\"\r\n\r\nYapYap\r\n"));
        assert!(text.contains("name=\"keywords[]\"\r\n\r\nTauri\r\n"));
        assert_eq!(text.matches("keywords[]").count(), 2);
        let none = String::from_utf8_lossy(&multipart_with(&wav(), &Default::default()).unwrap())
            .into_owned();
        assert!(!none.contains("prompt") && !none.contains("keywords"));
    }

    #[test]
    fn invalid_empty_and_oversized_audio_never_reach_provider() {
        struct NeverCalled;
        impl FinalSTT for NeverCalled {
            fn transcribe(
                &self,
                _: &[u8],
                _: &dyn Fn() -> crate::personalization::Hints,
            ) -> Result<String, String> {
                panic!("Invalid upload reached provider");
            }
        }
        for audio in [vec![], vec![0; 44], vec![0; MAX_AUDIO_BYTES + 1]] {
            assert!(finalize(&audio, &NeverCalled, "general", None).is_err());
        }
        let mut audio = wav();
        audio[40] = 8;
        assert!(finalize(&audio, &NeverCalled, "general", None).is_err());
    }

    #[test]
    fn response_preserves_unicode_newlines_and_identifiers() {
        assert_eq!(
            parse_transcript(
                br#"{"text":"Hello\n\u4f60\u597d MicroDuck XL330 https://example.com"}"#
            )
            .unwrap(),
            "Hello\n你好 MicroDuck XL330 https://example.com"
        );
        for response in [
            b"not json".as_slice(),
            br#"{"text":123}"#,
            br#"{}"#,
            br#"{"text":"hello\u0000hidden"}"#,
        ] {
            assert_eq!(
                parse_transcript(response).unwrap_err(),
                "transcription_response_invalid"
            );
        }
        assert_eq!(
            parse_transcript(br#"{"text":"  "}"#).unwrap_err(),
            "transcription_empty"
        );
    }

    #[test]
    fn failed_provider_can_retry_the_same_original_audio() {
        use std::cell::Cell;
        struct RetryFake(Cell<bool>);
        impl FinalSTT for RetryFake {
            fn transcribe(
                &self,
                audio: &[u8],
                _: &dyn Fn() -> crate::personalization::Hints,
            ) -> Result<String, String> {
                assert_eq!(audio, wav());
                if self.0.replace(true) {
                    Ok("Recovered dictation".into())
                } else {
                    Err("validation_network_failed".into())
                }
            }
        }
        let audio = wav();
        let provider = RetryFake(Cell::new(false));
        assert!(finalize(&audio, &provider, "general", None).is_err());
        assert_eq!(
            finalize(&audio, &provider, "general", None).unwrap(),
            "Recovered dictation"
        );
        assert_eq!(audio, wav());
    }

    #[test]
    fn http_errors_are_fixed_codes() {
        for (status, code) in [
            (401, "transcription_unauthorized"),
            (403, "transcription_forbidden"),
            (404, "transcription_model_unavailable"),
            (413, "transcription_audio_too_large"),
            (429, "transcription_rate_limited"),
            (503, "transcription_provider_unavailable"),
            (302, "transcription_redirect"),
            (400, "transcription_unexpected_response"),
        ] {
            assert_eq!(transcription_status(status).unwrap_err(), code);
        }
    }

    #[test]
    fn captured_wav_passes_the_upload_checks() {
        let mut buffer = crate::pcm_buffer::PcmBuffer::new();
        buffer.set_rate(48_000).unwrap();
        buffer.append(&[0.5, -1.0, 0.25, 0.0]).unwrap();
        let wav = buffer.encode_wav().unwrap();
        assert!(validate_audio(&wav).is_ok());
        assert!(multipart_with(&wav, &Default::default()).is_ok());
    }

    #[test]
    fn multipart_uses_explicit_profile_hints_without_accepting_arbitrary_text() {
        let assistant = crate::personalization::hints_for_profile("assistant");
        let body =
            String::from_utf8_lossy(&multipart_with(&wav(), &assistant).unwrap()).into_owned();
        assert!(body.contains("name=\"prompt\"\r\n\r\nAn instruction to an AI assistant"));
        assert!(body.contains("name=\"keywords[]\"\r\n\r\nTypeScript\r\n"));

        for other in ["general", "off", "custom prompt injection"] {
            let hints = crate::personalization::hints_for_profile(other);
            let body =
                String::from_utf8_lossy(&multipart_with(&wav(), &hints).unwrap()).into_owned();
            assert!(!body.contains("name=\"prompt\""));
            assert!(!body.contains("custom prompt injection"));
            assert!(!body.contains("TypeScript"));
        }
    }

    #[test]
    fn upload_and_try_again_use_live_session_screen_words_until_forgotten_or_disabled() {
        let _shared = crate::screen_words::test_guard();
        let sid = "transcribe-retry-session-1";
        crate::screen_words::seed_session_for_test(
            sid,
            vec!["liveTranscription.ts".into(), "Priya".into()],
        );

        // Try again may come after many other dictations.
        for other in 0..10 {
            crate::screen_words::seed_session_for_test(
                &format!("transcribe-other-{other}"),
                vec![format!("OtherWord{other}")],
            );
        }

        // Initial upload and Try again both resolve hints through the real session store.
        let first_hints = crate::personalization::hints_for_dictation("code", Some(sid));
        let retry_hints = crate::personalization::hints_for_dictation("code", Some(sid));
        let first_body =
            String::from_utf8_lossy(&multipart_with(&wav(), &first_hints).unwrap()).into_owned();
        let retry_body =
            String::from_utf8_lossy(&multipart_with(&wav(), &retry_hints).unwrap()).into_owned();
        for body in [&first_body, &retry_body] {
            assert!(body.contains("name=\"keywords[]\"\r\n\r\nliveTranscription.ts\r\n"));
            assert!(body.contains("name=\"keywords[]\"\r\n\r\nPriya\r\n"));
        }

        // Forgetting the session removes its words from subsequent uploads.
        crate::screen_words::forget_screen_words(sid.into());
        let after_forget = crate::personalization::hints_for_dictation("code", Some(sid));
        let body_forgotten =
            String::from_utf8_lossy(&multipart_with(&wav(), &after_forget).unwrap()).into_owned();
        assert!(!body_forgotten.contains("liveTranscription.ts"));
        assert!(!body_forgotten.contains("Priya"));

        // Revoking/disabling clears another kept session before its retry runs.
        let sid2 = "transcribe-retry-session-2";
        crate::screen_words::seed_session_for_test(sid2, vec!["Kowalski".into()]);
        assert!(
            crate::personalization::hints_for_dictation("general", Some(sid2))
                .keywords
                .iter()
                .any(|k| k == "Kowalski")
        );
        crate::screen_words::disable_and_clear();
        let after_disable = crate::personalization::hints_for_dictation("general", Some(sid2));
        let body_disabled =
            String::from_utf8_lossy(&multipart_with(&wav(), &after_disable).unwrap()).into_owned();
        assert!(!body_disabled.contains("Kowalski"));
    }

    /// Stands in for the request: waits for the key while the switch may go
    /// off, then reports the hints it would be built with.
    struct SlowKey {
        switched_off: bool,
    }
    impl FinalSTT for SlowKey {
        fn transcribe(
            &self,
            _: &[u8],
            hints: &dyn Fn() -> crate::personalization::Hints,
        ) -> Result<String, String> {
            if self.switched_off {
                crate::screen_words::disable_and_clear();
            }
            Ok(hints().keywords.join(" "))
        }
    }

    #[test]
    fn words_switched_off_while_the_key_is_read_are_not_uploaded() {
        let _shared = crate::screen_words::test_guard();
        let sid = "transcribe-waiting";
        crate::screen_words::seed_session_for_test(sid, vec!["Kowalski".into()]);
        let upload = |switched_off| {
            finalize(&wav(), &SlowKey { switched_off }, "general", Some(sid)).unwrap()
        };
        assert!(upload(false).contains("Kowalski"));
        assert!(!upload(true).contains("Kowalski"));
    }

    #[test]
    #[ignore = "Real OpenAI request with invalid fixture key and synthetic silence; reads no saved credential"]
    fn openai_rejects_invalid_transcription_key() {
        let body = multipart_with(&wav(), &Default::default()).unwrap();
        let result = crate::openai::request(
            "sk-disposable-invalid-transcription-fixture",
            "POST",
            "/v1/audio/transcriptions",
            &body,
            Some(&format!("multipart/form-data; boundary={BOUNDARY}")),
            transcription_status,
            true,
        );
        assert_eq!(result.unwrap_err(), "transcription_unauthorized");
    }
}
