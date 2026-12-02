use super::{Coordinates, DormitoryInfo, LeaveRecord, OfClient, Result, Transition, error, schema};
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;
use swu_core::{
    AccountCredentials, AttemptEntry, AttemptStage, AttemptStatus, ErrorCategory, OfAuthenticator,
    RuntimeLockFactory, RuntimeLockGuard, StatusStore, epoch_millis, today_shanghai,
};
use tokio::time::sleep;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckinOutcome {
    OnLeave,
    NoTask,
    AlreadyCheckedIn,
    NeedsLocation,
    Ready,
    Confirmed,
}

struct Task {
    transition: Transition,
    dorm: DormitoryInfo,
    date: String,
}
enum Preparation {
    Stop(CheckinOutcome),
    Pending(Task),
}

pub struct CheckinService<'a> {
    client: &'a OfClient,
    expected_student_id: &'a str,
}

impl<'a> CheckinService<'a> {
    pub fn new(client: &'a OfClient, expected_student_id: &'a str) -> Self {
        Self {
            client,
            expected_student_id,
        }
    }

    async fn identity(&self) -> Result<()> {
        if self.client.profile().await?.student_id != self.expected_student_id {
            return Err(error(
                ErrorCategory::CredentialRejected,
                "profile",
                "当前身份与指定学号不符",
                false,
            ));
        }
        Ok(())
    }
    async fn prepare(&self) -> Result<Preparation> {
        let date = today_shanghai();
        self.identity().await?;
        if self
            .client
            .leave_pages(true)
            .await?
            .iter()
            .any(LeaveRecord::active)
        {
            return Ok(Preparation::Stop(CheckinOutcome::OnLeave));
        }
        let Some(transition) = self.client.transition().await? else {
            return Ok(Preparation::Stop(CheckinOutcome::NoTask));
        };
        if transition.checked() {
            return Ok(Preparation::Stop(CheckinOutcome::AlreadyCheckedIn));
        }
        let dorm = self.client.dorm().await?;
        Ok(Preparation::Pending(Task {
            transition,
            dorm,
            date,
        }))
    }
    async fn verify(&self, coords: Coordinates) -> Result<()> {
        if self.client.verify(coords).await?.is_area {
            Ok(())
        } else {
            Err(error(
                ErrorCategory::LocationOutOfArea,
                "verify",
                "学校未确认当前位置在签到范围内",
                false,
            ))
        }
    }
    pub async fn probe(&self, coords: Option<Coordinates>) -> Result<CheckinOutcome> {
        match self.prepare().await? {
            Preparation::Stop(outcome) => Ok(outcome),
            Preparation::Pending(_) => match coords {
                Some(coords) => {
                    self.verify(coords).await?;
                    Ok(CheckinOutcome::Ready)
                }
                None => Ok(CheckinOutcome::NeedsLocation),
            },
        }
    }
    pub async fn doctor(
        auth: &dyn OfAuthenticator,
        creds: &AccountCredentials,
        coords: Option<Coordinates>,
        timeout: Duration,
    ) -> Result<CheckinOutcome> {
        let token = auth.authenticate_of(creds).await?;
        let client = OfClient::new(token, timeout)?;
        let service = CheckinService::new(&client, &creds.username);
        service.identity().await?;
        let leaves = client.leaves().await?;
        client.dorm().await?;
        let transition = client.transition().await?;
        if let Some(point) = coords {
            service.verify(point).await?
        }
        if leaves.iter().any(LeaveRecord::active) {
            return Ok(CheckinOutcome::OnLeave);
        }
        Ok(match transition {
            None => CheckinOutcome::NoTask,
            Some(t) if t.checked() => CheckinOutcome::AlreadyCheckedIn,
            Some(_) if coords.is_none() => CheckinOutcome::NeedsLocation,
            Some(_) => CheckinOutcome::Ready,
        })
    }
    pub async fn run(
        &self,
        coords: Coordinates,
        locks: &dyn RuntimeLockFactory,
        status: &dyn StatusStore,
        profile: &str,
    ) -> Result<CheckinOutcome> {
        let guard = locks.try_acquire(profile)?;
        self.run_locked(coords, guard, status, profile).await
    }
    pub async fn run_locked(
        &self,
        coords: Coordinates,
        guard: Box<dyn RuntimeLockGuard>,
        status: &dyn StatusStore,
        profile: &str,
    ) -> Result<CheckinOutcome> {
        let date = today_shanghai();
        let result = self.execute(coords).await;
        let (status_code, stage, category) = match &result {
            Ok(outcome) => (
                match outcome {
                    CheckinOutcome::Confirmed => AttemptStatus::Success,
                    CheckinOutcome::AlreadyCheckedIn => AttemptStatus::AlreadyCheckedIn,
                    CheckinOutcome::OnLeave => AttemptStatus::OnLeave,
                    CheckinOutcome::NoTask => AttemptStatus::NoTask,
                    _ => AttemptStatus::Failed,
                },
                AttemptStage::Complete,
                None,
            ),
            Err(err) => (
                if err.stage == "readback" {
                    AttemptStatus::Unconfirmed
                } else {
                    AttemptStatus::Failed
                },
                match err.stage {
                    "profile" => AttemptStage::Profile,
                    "leave" => AttemptStage::Leave,
                    "transition" => AttemptStage::Transition,
                    "dorm" | "location" => AttemptStage::Location,
                    "verify" => AttemptStage::Verify,
                    "readback" => AttemptStage::Readback,
                    _ => AttemptStage::Submit,
                },
                Some(err.category),
            ),
        };
        let saved = status.append(
            profile,
            &date,
            AttemptEntry {
                timestamp: epoch_millis(),
                status_code,
                stage,
                category,
            },
        );
        drop(guard);
        if saved.is_err() && result.is_ok() {
            return Err(error(
                ErrorCategory::StorageError,
                "status",
                "本次检查已结束，状态记录未保存，请只读核对签到结果",
                false,
            ));
        }
        result
    }
    async fn execute(&self, coords: Coordinates) -> Result<CheckinOutcome> {
        let mut prepared = self.prepare().await;
        // Retry the read-only preparation once. Verification and submission each run at most once.
        if matches!(&prepared, Ok(Preparation::Stop(CheckinOutcome::NoTask)))
            || prepared.as_ref().is_err_and(|e| e.retryable)
        {
            sleep(Duration::from_millis(500)).await;
            prepared = self.prepare().await;
        }
        let task = match prepared? {
            Preparation::Stop(outcome) => return Ok(outcome),
            Preparation::Pending(task) => task,
        };
        self.verify(coords).await?;
        if task.date != today_shanghai() {
            return Err(schema("transition"));
        }
        let record_id = task
            .transition
            .record_id
            .as_ref()
            .ok_or_else(|| schema("transition"))?;
        let form_id = task
            .transition
            .form_id
            .as_ref()
            .ok_or_else(|| schema("transition"))?;
        let id_text = form_id
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| form_id.to_string());
        // Only send measured coordinates and properties confirmed by the school.
        let mut map = serde_json::to_value(coords).map_err(|_| schema("location"))?;
        map["time"] = Value::from(epoch_millis());
        map["isArea"] = Value::Bool(true);
        let payload = json!({"id":record_id,"formId":form_id,"tsrq":task.date,"xh":self.expected_student_id,
            "qdsj":["21:00","23:30"],"qsqddd":task.dorm.building,"qdbj":task.dorm.room,"qddz":map});
        let req = self
            .client
            .post("form-instance/save")
            .query(&[("formId", id_text.as_str()), ("isSubmitProcess", "false")])
            .json(&payload);
        // The upstream may commit even when its response is lost. Resolve all outcomes by reading the same task.
        let submitted = self.client.request(req, "submit").await;
        for n in 0..4 {
            if n > 0 {
                sleep(Duration::from_millis(500)).await
            }
            if task.date != today_shanghai() {
                break;
            }
            if let Ok(Some(current)) = self.client.transition().await
                && current.checked()
                && current.record_id.as_ref() == Some(record_id)
            {
                return Ok(CheckinOutcome::Confirmed);
            }
        }
        let category = submitted
            .err()
            .map(|err| err.category)
            .unwrap_or(ErrorCategory::Unknown);
        Err(error(
            category,
            "readback",
            "提交结果未能确认，请在办事大厅查看今日记录",
            false,
        ))
    }
}
