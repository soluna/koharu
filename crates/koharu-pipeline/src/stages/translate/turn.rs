//! A page's turn of the conversation.

use std::io;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use koharu_llm::{
    KOHARU, PromptError,
    rig::{
        completion::{
            GenerationOptions, Message, Reasoning, Usage,
            message::{DocumentSourceKind, Image, ImageMediaType, UserContent},
        },
        driver::DynModel,
        operation::Completion,
        structured_output::json_in_text,
    },
};
use rig_memory::estimate_message_tokens;
use serde::Serialize as _;
use serde_json::{Map, Value, json};

use super::{Conversation, Exchange};
use crate::stages::Failed;

pub(super) struct Turn<'a> {
    system: String,
    /// The target, as [`super::target_lang`] writes it.
    target: String,
    page: String,
    keys: Vec<String>,
    texts: &'a [String],
    /// The page, which the model sees with its texts.
    image: Option<&'a str>,
    reasoning: Option<Reasoning>,
}

impl<'a> Turn<'a> {
    pub(super) fn new(
        system: String,
        target: String,
        texts: &'a [String],
        image: Option<&'a str>,
        reasoning: Option<Reasoning>,
    ) -> Self {
        let keys = keys(texts.len());
        Self {
            system,
            target,
            page: numbered(&keys, texts),
            keys,
            texts,
            image,
            reasoning,
        }
    }

    /// The page's translations, asked after as many exchanges of `history` as
    /// `conversation` finds room for.
    pub(super) async fn take(
        mut self,
        conversation: &mut Conversation,
        history: &[Exchange],
        model: &DynModel<Completion>,
        names: &[(usize, &str)],
    ) -> Result<Vec<String>> {
        let message = self.message(model);
        // What every request sends beside the history, as rig estimates it.
        let system = Message::System {
            content: self.system.clone(),
        };
        let mut asked = estimate_message_tokens(&system) + estimate_message_tokens(&message);
        let window = conversation.window(history, asked, model);
        let mut answer = self.ask(model, &message, window).await?;
        // A small model can copy the preceding answer, even just its opening.
        if let Some(last) = answer.sent.last()
            && self.echoes(&answer.translations, &last.texts, &last.translations)
        {
            tracing::info!("the answer echoed the page before's; asking again without the history");
            answer = self.ask(model, &message, &[]).await?;
        }
        let consistent = |lines: &[String]| names.iter().all(|&(i, name)| lines[i].contains(name));
        if !consistent(&answer.translations) {
            self.system.push_str("\n\nPreserve these character names exactly in the indicated values, handling titles separately:");
            for &(index, name) in names {
                self.system
                    .push_str(&format!("\n{}: {}", self.keys[index], name));
            }
            // Keep the first valid page on refusal or a second miss. Never
            // replace substrings in dialogue to enforce a spelling.
            if let Ok(retry) = self.ask(model, &message, &[]).await
                && consistent(&retry.translations)
            {
                asked = estimate_message_tokens(&Message::System {
                    content: self.system,
                }) + estimate_message_tokens(&message);
                answer = retry;
            }
        }
        conversation.record(window, answer.sent, asked, &answer.usage);
        Ok(answer.translations)
    }

    /// The answer to `message` after `history`, asked again in each way that
    /// may help when it got none.
    async fn ask<'h>(
        &self,
        model: &DynModel<Completion>,
        message: &Message,
        history: &'h [Exchange],
    ) -> Result<Answer<'h>> {
        let agent = request_builder(
            model,
            schema(&self.keys)?,
            &self.system,
            &self.target,
            self.reasoning,
        )
        .build();
        let request = async |Attempt { sent, temperature }: Attempt<'h>| {
            let history = sent.iter().flat_map(|it| it.messages.iter().cloned());
            let mut request = agent.prompt(message.clone()).history(history);
            if let Some(temperature) = temperature {
                request = request.temperature(temperature);
            }
            let response = request.await?;
            // rig holds the answer to the schema, so what's left to refuse is
            // a blank text.
            let translations = answers(&response.output(), &self.keys).map_err(|error| Missed {
                why: Some(Refusal::Blank),
                error,
            })?;
            // The first call's covers the system prompt, the history, and the
            // page; one asked again also read the first answer.
            let usage = response
                .completion_calls
                .first()
                .map_or_else(Usage::default, |call| call.usage);
            Ok(Answer {
                translations,
                usage,
                sent,
            })
        };
        let first = Attempt {
            sent: history,
            temperature: None,
        };
        let mut missed: Missed = match request(first).await {
            Ok(answer) => return Ok(answer),
            Err(missed) => missed,
        };
        for attempt in remedies(missed.why, model, history) {
            tracing::info!(
                exchanges = attempt.sent.len(),
                temperature = attempt.temperature,
                "asking the page again"
            );
            match request(attempt).await {
                Ok(answer) => return Ok(answer),
                Err(again) => missed = again,
            }
        }
        Err(missed.into())
    }

    /// The page's texts, after the page itself when the model sees it, which
    /// one that reads no images doesn't.
    fn message(&self, model: &DynModel<Completion>) -> Message {
        let mut content = Vec::new();
        match self.image {
            Some(image) if model.spec().is_some_and(|spec| spec.input.image) => {
                content.push(UserContent::Image(Image {
                    data: DocumentSourceKind::Base64(image.to_owned()),
                    media_type: Some(ImageMediaType::JPEG),
                    detail: None,
                    native: None,
                }));
            }
            Some(_) => {
                tracing::warn!("the translation model reads no images; leaving the page's out")
            }
            None => {}
        }
        content.push(UserContent::text(self.page.clone()));
        Message::from(content)
    }

    /// A repeated answer across much of the page, or two lines copied
    /// from the previous answer with a possible change of ending.
    fn echoes(&self, translations: &[String], sources: &[String], previous: &[String]) -> bool {
        if sources == self.texts {
            return false;
        }
        let same = translations
            .iter()
            .zip(previous)
            .filter(|(new, old)| new == old)
            .count();
        if same >= 2 && 2 * same >= translations.len() {
            return true;
        }

        fn letters(text: &str) -> impl Iterator<Item = char> {
            text.chars().filter(|c| c.is_alphanumeric())
        }

        let ([first, second, ..], [old_first, old_second, ..]) = (translations, previous) else {
            return false;
        };
        if letters(first).count() < 3 || !letters(first).eq(letters(old_first)) {
            return false;
        }
        // Both pairs of source lines must differ beyond punctuation and spacing.
        if self.texts.len() < 2 || sources.len() < 2 {
            return false;
        }
        for (new, old) in self.texts.iter().zip(sources).take(2) {
            if letters(new).next().is_none()
                || letters(old).next().is_none()
                || letters(new).eq(letters(old))
            {
                return false;
            }
        }
        let prefix = letters(second)
            .zip(letters(old_second))
            .take_while(|(new, old)| new == old)
            .count();
        prefix >= 6 && 2 * prefix >= letters(second).count().max(letters(old_second).count())
    }
}

pub(super) fn request_builder(
    model: &DynModel<Completion>,
    schema: schemars::Schema,
    system: &str,
    target: &str,
    reasoning: Option<Reasoning>,
) -> koharu_llm::AgentBuilder {
    let mut options = GenerationOptions::default();
    if let Some(reasoning) = reasoning {
        options = options.reasoning(reasoning);
    }
    let builder = koharu_llm::answers(model, schema)
        .preamble(system)
        .options(options);
    // Koharu's own models get the target as their chat template's
    // `target_lang`, which PLaMo 3 Translate's reads; a hosted model would
    // refuse the parameter.
    match model.spec().map(|spec| spec.provider.vendor()) {
        Some(KOHARU) => builder.additional_params(json!({"target_lang": target})),
        _ => builder,
    }
}

/// A request for a page.
struct Attempt<'h> {
    /// The history it sends.
    sent: &'h [Exchange],
    /// Its temperature; the model's own when unset.
    temperature: Option<f64>,
}

/// A page's translations, and the request that got them.
struct Answer<'h> {
    translations: Vec<String>,
    /// What the provider counted for the request.
    usage: Usage,
    /// The history the request sent.
    sent: &'h [Exchange],
}

/// Why a page got no answer it can take, which is the page's alone: a request
/// that failed otherwise would fail for the next page too.
#[derive(Clone, Copy)]
enum Refusal {
    /// The provider blocked the page, or its answer, for its content.
    Blocked,
    /// The page doesn't fit the model's window.
    TooLong,
    /// The answer was cut off.
    CutOff,
    /// The answer doesn't fit its schema.
    Misfit,
    /// The answer leaves a text blank, which the schema allows. A sentence
    /// split over balloons can end in fewer of them in the target, and leave
    /// the last with nothing.
    Blank,
}

/// A request that got a page no translations.
struct Missed {
    /// Why, when it's the page's alone.
    why: Option<Refusal>,
    error: anyhow::Error,
}

impl From<PromptError> for Missed {
    fn from(error: PromptError) -> Self {
        let why = match &error {
            PromptError::Report(report) if report.refusal => Some(Refusal::Blocked),
            PromptError::Report(report) if report.is_context_overflow() => Some(Refusal::TooLong),
            // rig words an answer that was cut off as a cancelled run.
            PromptError::Cancelled { .. } => Some(Refusal::CutOff),
            PromptError::OutputSchemaMismatch { .. } => Some(Refusal::Misfit),
            _ => None,
        };
        let error = match error {
            PromptError::Cancelled { reason, .. } => anyhow!(reason),
            error => error.into(),
        };
        Self { why, error }
    }
}

impl From<Missed> for anyhow::Error {
    fn from(Missed { why, error }: Missed) -> Self {
        match why {
            Some(_) => Failed(error).into(),
            None => error,
        }
    }
}

/// How a page that got no answer after `history`, for `why`, is asked again,
/// in turn.
fn remedies<'h>(
    why: Option<Refusal>,
    model: &DynModel<Completion>,
    history: &'h [Exchange],
) -> Vec<Attempt<'h>> {
    let spec = model.spec();
    let after = |sent| Attempt {
        sent,
        temperature: None,
    };
    let newer = &history[history.len().div_ceil(2)..];
    match why {
        // A local model decodes greedily or close to it, and would answer the
        // same way, such as one that kept repeating itself. OpenAI's Whisper
        // falls back so (`decode_with_fallback`, whisper/transcribe.py at
        // 86098128).
        Some(Refusal::CutOff | Refusal::Blank)
            if spec.is_some_and(|it| it.provider.vendor() == KOHARU) =>
        {
            [0.4, 0.8]
                .map(|temperature| Attempt {
                    sent: history,
                    temperature: Some(temperature),
                })
                .into()
        }
        // A hosted model samples, so it can fill every text the next time.
        Some(Refusal::Blank) => vec![after(history)],
        _ if history.is_empty() => Vec::new(),
        // The history may be what's blocked.
        Some(Refusal::Blocked) => vec![after(&[])],
        Some(Refusal::TooLong) => vec![after(newer)],
        // A model that doesn't say its window cuts an answer off at its end.
        Some(Refusal::CutOff) if spec.is_none_or(|it| it.input_limit().is_none()) => {
            vec![after(newer)]
        }
        _ => Vec::new(),
    }
}

/// A key for each of `count` texts, numbered from 1 and padded to one width,
/// so they sort in reading order wherever an object's keys are sorted. The
/// width has a digit to spare, so every key opens with a 0: JavaScript puts
/// a key that reads as a whole number, such as `10`, at the front of an
/// object, and LM Studio, which parses the schema so, would ask for the
/// answer's texts in that order.
pub(super) fn keys(count: usize) -> Vec<String> {
    let width = count.to_string().len() + 1;
    (1..=count)
        .map(|number| format!("{number:0width$}"))
        .collect()
}

/// The page as a JSON object of `keys` to `texts`, a text a line.
pub(super) fn numbered(keys: &[String], texts: &[String]) -> String {
    format!("{:#}", object(keys, texts))
}

/// The answer of `translations` to `keys` as a local model writes one: on one
/// line, with the separators koharu-llm's grammar holds it to (`grammar` in
/// `local/wire.rs`), so the history never shows the model an answer laid out
/// as it can't write one.
pub(super) fn answer(keys: &[String], translations: &[String]) -> String {
    let mut bytes = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut bytes, Separators);
    object(keys, translations)
        .serialize(&mut serializer)
        .expect("a JSON value writes to memory");
    String::from_utf8(bytes).expect("serde_json writes UTF-8")
}

/// serde_json's compact form with the grammar's separators.
struct Separators;

impl serde_json::ser::Formatter for Separators {
    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        out: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.begin_object_key(out, first)
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        out: &mut W,
        first: bool,
    ) -> io::Result<()> {
        match first {
            true => Ok(()),
            false => out.write_all(b", "),
        }
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, out: &mut W) -> io::Result<()> {
        out.write_all(b": ")
    }
}

/// A JSON object of `keys` to `texts`.
fn object(keys: &[String], texts: &[String]) -> Value {
    Value::Object(
        keys.iter()
            .cloned()
            .zip(texts.iter().cloned().map(Value::String))
            .collect(),
    )
}

/// An object with a string for each of `keys`. Every property is required,
/// so rig's rewrite toward strict mode leaves it as it is.
fn schema(keys: &[String]) -> Result<schemars::Schema> {
    let properties: Map<String, Value> = keys
        .iter()
        .map(|key| (key.clone(), json!({"type": "string"})))
        .collect();
    schemars::Schema::try_from(json!({
        "type": "object",
        "properties": properties,
        "required": keys,
        "additionalProperties": false,
    }))
    .context("the answer's schema isn't valid")
}

/// The translation for each of `keys` in `answer`, which must hold exactly
/// those keys, each a text that isn't blank. A model asked in its prompt can
/// write prose or a code fence around it.
fn answers(answer: &str, keys: &[String]) -> Result<Vec<String>> {
    let mut answer: Map<String, Value> =
        json_in_text(answer).context("the answer isn't a JSON object")?;
    let translations = keys
        .iter()
        .map(|key| match answer.remove(key) {
            Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.trim().to_owned()),
            Some(Value::String(_)) => bail!("the answer leaves text {key} blank"),
            Some(_) => bail!("the answer for text {key} isn't text"),
            None => bail!("the answer leaves text {key} out"),
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(answer.is_empty(), "the answer has texts the page doesn't");
    Ok(translations)
}

#[cfg(test)]
mod tests {
    use indoc::indoc;
    use koharu_llm::rig::completion::FinishReason;
    use rig_core::{
        catalog::ModelSpec,
        providers::registry::ProviderId,
        test_utils::{MockCompletionModel, MockTurn},
    };

    use super::*;

    #[tokio::test]
    async fn a_local_answer_cut_off_is_asked_for_again_sampled() -> Result<()> {
        let mock = MockCompletionModel::from_turns([
            MockTurn::text(r#"{"01": "Aaaaaa"#).with_finish_reason(FinishReason::Length),
            MockTurn::text(r#"{"01": "Argh!"}"#),
        ])
        .priced_as(ModelSpec::new(ProviderId::declare(KOHARU)?, "mock"));
        let texts = ["ぎゃああ".to_owned()];
        let answer = Turn::new("Translate.".to_owned(), "en".to_owned(), &texts, None, None)
            .take(
                &mut Conversation::default(),
                &[],
                &mock.clone().erase(),
                &[],
            )
            .await?;
        assert_eq!(answer, ["Argh!"]);
        let requests = mock.requests();
        let temperatures: Vec<_> = requests.iter().map(|asked| asked.temperature).collect();
        assert_eq!(temperatures, [None, Some(0.4)]);
        Ok(())
    }

    #[tokio::test]
    async fn an_answer_with_a_blank_text_is_asked_for_again() -> Result<()> {
        let mock = MockCompletionModel::from_turns([
            MockTurn::text(r#"{"01": "I found your umbrella.", "02": ""}"#),
            MockTurn::text(r#"{"01": "Your umbrella?", "02": "I found it."}"#),
        ]);
        let texts = ["君の傘を".to_owned(), "見つけたんだ".to_owned()];
        let answer = Turn::new("Translate.".to_owned(), "en".to_owned(), &texts, None, None)
            .take(&mut Conversation::default(), &[], &mock.erase(), &[])
            .await?;
        assert_eq!(answer, ["Your umbrella?", "I found it."]);
        Ok(())
    }

    #[tokio::test]
    async fn glossary_retry_must_keep_every_required_name() -> Result<()> {
        let first = r#"{"01":"Chie!","02":"Mina?"}"#;
        let texts = ["ちえりちゃん！".to_owned(), "ミナさん？".to_owned()];
        for (retry, expected) in [
            (r#"{"01":"Chieri!","02":"Mina?"}"#, "Chieri!"),
            (r#"{"01":"Chieri!","02":"Mila?"}"#, "Chie!"),
        ] {
            let mock =
                MockCompletionModel::from_turns([MockTurn::text(first), MockTurn::text(retry)]);
            let result = Turn::new("Translate.".into(), "en".into(), &texts, None, None)
                .take(
                    &mut Conversation::default(),
                    &[],
                    &mock.clone().erase(),
                    &[(0, "Chieri"), (1, "Mina")],
                )
                .await?;
            assert_eq!(result, [expected, "Mina?"]);
            assert_eq!(mock.request_count(), 2);
        }
        Ok(())
    }

    #[test]
    fn a_short_page_can_echo_at_the_start_of_a_long_one() {
        let texts = [
            "鍵はどこ？",
            "机の上だよ",
            "ないよ",
            "本当？",
            "見て",
            "あれ",
            "棚かな",
            "違う",
            "あった",
            "よかった",
        ]
        .map(str::to_owned);
        let turn = Turn::new("Translate.".into(), "zh".into(), &texts, None, None);
        let sources = ["雪が降った", "朝までに庭が真っ白になるね"].map(str::to_owned);
        let previous = ["下雪了啊……", "等到明天早上，院子就白了"].map(str::to_owned);
        let mut translations = [
            "下雪了啊...",
            "等到明天早上 庭院会变白的",
            "没有",
            "真的？",
            "你看",
            "咦",
            "架子上？",
            "不对",
            "找到了",
            "太好了",
        ]
        .map(str::to_owned);
        assert!(turn.echoes(&translations, &sources, &previous));
        for i in 0..2 {
            let mut repeated = sources.clone();
            repeated[i] = format!("{}！", texts[i]);
            assert!(!turn.echoes(&translations, &repeated, &previous));
        }
        for second in ["等到明天早饭后", "等到明天早上再决定要不要去海边"] {
            translations[1] = second.into();
            assert!(!turn.echoes(&translations, &sources, &previous));
        }
        translations[1] = previous[1].clone();
        translations[0] = "下雪了啊喂".into();
        assert!(!turn.echoes(&translations, &sources, &previous));
        for first in ["！！", "好啊"] {
            translations[0] = first.into();
            let mut old = previous.clone();
            old[0] = first.into();
            assert!(!turn.echoes(&translations, &sources, &old));
        }
    }

    #[test]
    fn keys_sort_in_reading_order_and_none_is_a_whole_number() {
        let mut sorted = keys(12);
        sorted.sort();
        assert_eq!(sorted, keys(12));
        assert_eq!(keys(12)[0], "001");
        assert!(keys(12).iter().all(|key| key.starts_with('0')));
    }

    #[test]
    fn an_answer_must_hold_every_text_and_no_other() {
        let keys = keys(2);
        assert_eq!(
            answers(r#"{"01": " One ", "02": "Two"}"#, &keys).expect("an answer"),
            ["One", "Two"]
        );
        assert!(answers(r#"{"01": "One"}"#, &keys).is_err());
        assert!(answers(r#"{"01": "One", "02": " "}"#, &keys).is_err());
        assert!(answers(r#"{"01": "One", "02": "Two", "03": "Three"}"#, &keys).is_err());
        assert!(answers("One, Two", &keys).is_err());
        let fenced = indoc! {r#"
            ```json
            {"01": "One", "02": "Two"}
            ```"#
        };
        assert_eq!(answers(fenced, &keys).expect("an answer"), ["One", "Two"]);
    }
}
