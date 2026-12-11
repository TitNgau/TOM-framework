//! Integration fixture for an independently defined FLAC output adapter.
#[cfg(unix)]
mod unix_example {
    use serde::{Deserialize, Serialize};
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::{
        path::Path,
        process::{Command, Stdio},
        sync::Arc,
        thread,
        time::{Duration, Instant},
    };
    use tom_core::{
        ContentRange,
        computation::StreamDefinition,
        original::{OriginalMedia, OriginalSignal},
    };
    use tom_media::production::pipeline::{AdapterPlan, Input, Program};
    use tom_sdk::{
        Access, Error, Result, Session,
        production::{JobStatus, ProductionPolicy, StreamExecution, StreamExecutor},
    };

    struct Flac;

    #[derive(Deserialize, Serialize)]
    #[serde(deny_unknown_fields)]
    struct Configuration {
        compression_level: u8,
        gain: f32,
    }

    fn parameters(plan: &Program) -> Result<(&AdapterPlan, Configuration, u64, u64)> {
        let Program::Adapter(plan) = plan else {
            return Err(Error::ContractMismatch);
        };
        let [input] = plan.uses.as_slice() else {
            return Err(Error::ContractMismatch);
        };
        let Some(ContentRange::AudioSamples { start, end }) = input.range else {
            return Err(Error::ContractMismatch);
        };
        let config: Configuration = serde_json::from_value(plan.configuration.clone())?;
        if config.compression_level > 12 || !config.gain.is_finite() || start >= end {
            return Err(Error::ContractMismatch);
        }
        Ok((plan, config, start, end))
    }

    impl StreamExecutor for Flac {
        fn definition(&self) -> StreamDefinition {
            StreamDefinition {
                implementation: "example.flac".into(),
                version: 1,
                configuration_schema: "example.flac.1".into(),
            }
        }

        fn validate(
            &self,
            program: &Program,
            media: &[&OriginalMedia],
            _: ProductionPolicy,
        ) -> Result<()> {
            let (plan, _, _, end) = parameters(program)?;
            let source = media
                .get(plan.uses[0].input)
                .ok_or(Error::ContractMismatch)?;
            if source.evidence.container != "wav"
                || source.evidence.stream.channel_count != Some(1)
                || !matches!(source.signal, OriginalSignal::Audio(audio) if audio.frames >= end)
            {
                return Err(Error::ContractMismatch);
            }
            Ok(())
        }

        fn write(
            &self,
            program: &Program,
            mut inputs: Vec<Input>,
            run: StreamExecution<'_>,
        ) -> Result<()> {
            let (_, config, start, end) = parameters(program)?;
            let input = inputs.pop().ok_or(Error::ContractMismatch)?;
            let graph = format!(
                "atrim=start_sample={start}:end_sample={end},volume={}",
                config.gain
            );
            let mut worker = Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-n",
                    "-f",
                    "wav",
                    "-i",
                    "pipe:0",
                    "-af",
                    &graph,
                    "-c:a",
                    "flac",
                    "-sample_fmt",
                    "s16",
                    "-compression_level",
                    &config.compression_level.to_string(),
                    "-f",
                    "flac",
                    "-fs",
                    &run.output_bytes.to_string(),
                ])
                .arg(&run.destination.file)
                .stdin(Stdio::from(input.file))
                .spawn()?;
            while let Ok(None) = worker.try_wait() {
                if let Err(error) = run.cancel.check() {
                    worker.kill()?;
                    worker.wait()?;
                    return Err(error.into());
                }
                thread::sleep(Duration::from_millis(5));
            }
            if !worker.wait()?.success() {
                return Err(tom_media::Error::Backend.into());
            }
            Ok(())
        }
    }

    fn open(root: &Path) -> Result<Session> {
        let mut sdk = Session::open(
            tom_local::Project::open(root.join("project"))?,
            &root.join("resources"),
            root,
            root,
        )?;
        sdk.set_stream_executor(Arc::new(Flac))?;
        Ok(sdk)
    }

    fn ready(sdk: &Session, name: &str) -> Result<()> {
        let start = Instant::now();
        while matches!(
            sdk.production_status(Access::Query, name)?,
            JobStatus::Running
        ) {
            if start.elapsed() > Duration::from_secs(15) {
                return Err(tom_media::Error::Timeout.into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        if matches!(
            sdk.production_status(Access::Query, name)?,
            JobStatus::Ready
        ) {
            Ok(())
        } else {
            Err(tom_media::Error::Backend.into())
        }
    }

    pub fn run(root: &Path) -> Result<()> {
        let mut sdk = open(root)?;
        sdk.call(Access::Full, &json!({"op":"production_bind","request":"source","spec":{
            "file":"source.wav","source":{"member":{"stream":0,"channel":0},"decode_index":false}
        }}))?;
        ready(&sdk, "source")?;
        let revision = sdk.project().query().revision();
        let JobStatus::Committed { object: Some(key) } =
            sdk.commit_production(Access::Full, "source", revision)?
        else {
            return Err(Error::ContractMismatch);
        };
        let revision = sdk.project().query().revision();
        let plan = sdk.call(Access::Full, &json!({"op":"production_save_program","expected":revision,
            "spec":{"program":{"adapter":{"configuration":{"compression_level":8,"gain":0.25},
                "uses":[{"input":0,"range":{"AudioSamples":{"start":12000,"end":84000}}}]}}, "inputs":[key]}}))?;
        sdk.call(Access::Full, &json!({"op":"save"}))?;
        drop(sdk);
        let mut sdk = open(root)?;
        let revision = sdk.project().query().revision();
        sdk.call(Access::Full, &json!({"op":"production_run_program","request":"external-flac","spec":{
            "expected":revision,"computation":plan["key"],"file":"custom.flac","max_bytes":4*1024*1024
        }}))?;
        ready(&sdk, "external-flac")?;
        sdk.commit_production(Access::Full, "external-flac", revision)?;
        let reference = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(root.join("resources/source.wav"))
            .args([
                "-af",
                "atrim=start_sample=12000:end_sample=84000,volume=0.25",
                "-f",
                "s16le",
                "-",
            ])
            .output()?;
        let actual = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(root.join("custom.flac"))
            .args(["-f", "s16le", "-"])
            .output()?;
        if !reference.status.success()
            || !actual.status.success()
            || actual.stdout.len() != 72000 * 2
            || actual.stdout != reference.stdout
        {
            return Err(Error::ContractMismatch);
        }
        println!(
            "{}",
            json!({"plan":plan,"samples":72000,"decoded_sha256":format!("{:x}",Sha256::digest(&actual.stdout))})
        );
        Ok(())
    }
}

#[cfg(unix)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args_os()
        .nth(1)
        .ok_or("usage: production_adapter FIXTURE_ROOT")?;
    unix_example::run(std::path::Path::new(&root))?;
    Ok(())
}

#[cfg(not(unix))]
fn main() {}
