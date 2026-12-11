use super::*;
use tom_core::{ActionLabel, Placement};

impl Session {
    pub fn commit_scoped_action(
        &mut self,
        access: Access,
        expected: Revision,
        label: ActionLabel,
        edits: Vec<Edit>,
    ) -> Result<Revision> {
        access.require(Access::Full)?;
        Ok(self.project.commit_scoped(expected, label, edits)?)
    }
    pub fn undo_scoped_action(
        &mut self,
        access: Access,
        expected: Revision,
        scope: &str,
    ) -> Result<(Revision, ActionLabel)> {
        access.require(Access::Full)?;
        Ok(self.project.undo_in_scope(expected, scope)?)
    }
    pub fn redo_scoped_action(
        &mut self,
        access: Access,
        expected: Revision,
        scope: &str,
    ) -> Result<(Revision, ActionLabel)> {
        access.require(Access::Full)?;
        Ok(self.project.redo_in_scope(expected, scope)?)
    }
    pub fn instance(&self, access: Access, key: &str) -> Result<&Placement> {
        access.require(Access::Query)?;
        self.project
            .query()
            .placement(key)
            .ok_or_else(|| tom_core::Error::MissingReference.into())
    }

    pub(super) fn instance_call(
        &mut self,
        access: Access,
        op: &str,
        value: &Value,
    ) -> Result<Value> {
        match op {
            "general_instance" => {
                let mut placement = json!(self.instance(access, field(value, "id")?)?);
                wire_integer(&mut placement["generation"], false, true)?;
                placement_wire(&mut placement["spec"], true)?;
                parameters_wire(&mut placement["settings"], true)?;
                if placement["settings"].is_null() {
                    placement.as_object_mut().unwrap().remove("settings");
                }
                Ok(placement)
            }
            "general_action" => {
                access.require(Access::Full)?;
                let mut edits = val::<Vec<Value>>(value, "edits")?;
                if edits.len() > 64 {
                    return Err(tom_core::Error::ResourceLimit.into());
                }
                for edit in &mut edits {
                    if let Some(placement) = edit.get_mut("ChangePlacement") {
                        placement_wire(&mut placement["spec"], false)?;
                    } else if let Some(placement) = edit.get_mut("CreatePlacement") {
                        placement_wire(&mut placement["spec"], false)?;
                    } else if let Some(setting) = edit.get_mut("SetPlacementSettings") {
                        parameters_wire(&mut setting["settings"], false)?;
                    } else if let Some(register) = edit.get_mut("RegisterComputation") {
                        if let Some(configuration) = register.get_mut("Configuration") {
                            parameters_wire(configuration, false)?;
                        }
                    } else if let Some(row) = edit.get_mut("PutFact")
                        && let Some(map) = row
                            .get_mut("fact")
                            .and_then(|fact| fact.get_mut("ContentMap"))
                    {
                        for region in ["source", "target"] {
                            content_wire(&mut map[region]["range"], false)?;
                        }
                        if let Some(boundaries) = map["law"]
                            .get_mut("Boundaries")
                            .and_then(Value::as_array_mut)
                        {
                            for pair in boundaries {
                                for value in pair
                                    .as_array_mut()
                                    .ok_or_else(|| Error::invalid("boundary pair"))?
                                {
                                    wire_integer(value, false, false)?;
                                }
                            }
                        }
                    }
                }
                let edits = edits
                    .into_iter()
                    .map(serde_json::from_value)
                    .collect::<std::result::Result<Vec<Edit>, _>>()?;
                let revision = self.commit_scoped_action(
                    access,
                    revision(value)?,
                    val(value, "label")?,
                    edits,
                )?;
                Ok(json!({"revision":revision}))
            }
            "general_undo" | "general_redo" => {
                let scope = field(value, "scope")?;
                let expected = revision(value)?;
                let (revision, action) = if op == "general_undo" {
                    self.undo_scoped_action(access, expected, scope)?
                } else {
                    self.redo_scoped_action(access, expected, scope)?
                };
                Ok(json!({"revision":revision,"action":action}))
            }
            _ => Err(Error::invalid("instance operation")),
        }
    }
}

fn wire_integer(value: &mut Value, signed: bool, encode: bool) -> Result<()> {
    *value = if encode {
        Value::String(
            value
                .as_number()
                .ok_or_else(|| Error::invalid("integer field"))?
                .to_string(),
        )
    } else if signed {
        let text = value
            .as_str()
            .ok_or_else(|| Error::invalid("signed decimal string"))?;
        let n = text
            .parse::<i64>()
            .map_err(|_| Error::invalid("signed decimal string"))?;
        if n.to_string() != text {
            return Err(Error::invalid("canonical signed decimal"));
        }
        json!(n)
    } else {
        json!(protocol::u64str(value)?)
    };
    Ok(())
}

fn time_wire(value: &mut Value, encode: bool) -> Result<()> {
    let pair = value
        .as_array_mut()
        .filter(|a| a.len() == 2)
        .ok_or_else(|| Error::invalid("rational coordinate pair"))?;
    for n in pair {
        wire_integer(n, true, encode)?;
    }
    Ok(())
}

fn span_wire(value: &mut Value, encode: bool) -> Result<()> {
    let pair = value
        .as_array_mut()
        .filter(|a| a.len() == 2)
        .ok_or_else(|| Error::invalid("half-open interval"))?;
    for t in pair {
        time_wire(t, encode)?;
    }
    Ok(())
}

fn placement_wire(spec: &mut Value, encode: bool) -> Result<()> {
    let position = spec
        .get_mut("position")
        .ok_or_else(|| Error::invalid("position"))?;
    if let Some(range) = position.get_mut("Time") {
        span_wire(range, encode)?;
    } else if let Some(order) = position.get_mut("Order") {
        wire_integer(order, false, encode)?;
    } else if let Some(rect) = position.get_mut("Rect") {
        wire_integer(&mut rect["x"], true, encode)?;
        wire_integer(&mut rect["y"], true, encode)?;
    }
    if let Some(source) = spec.get_mut("source") {
        content_wire(source, encode)?;
    }
    Ok(())
}

fn content_wire(source: &mut Value, encode: bool) -> Result<()> {
    if let Some(range) = source.get_mut("VisualTime") {
        span_wire(range, encode)?;
    }
    for field in ["AudioSamples", "VisualFrames"] {
        if let Some(range) = source.get_mut(field) {
            wire_integer(&mut range["start"], false, encode)?;
            wire_integer(&mut range["end"], false, encode)?;
        }
    }
    Ok(())
}

fn parameters_wire(value: &mut Value, encode: bool) -> Result<()> {
    if let Some(parameters) = value.get_mut("parameters").and_then(Value::as_object_mut) {
        for parameter in parameters.values_mut() {
            if let Some(n) = parameter.get_mut("Integer") {
                wire_integer(n, true, encode)?;
            }
            if let Some(t) = parameter.get_mut("Rational") {
                time_wire(t, encode)?;
            }
        }
    }
    Ok(())
}
