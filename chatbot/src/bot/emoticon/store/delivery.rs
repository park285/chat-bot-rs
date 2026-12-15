use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{Connection, OptionalExtension, params};
use tokio_util::bytes::Bytes;

use super::{Error, SelectedImage, Store};
use crate::bot::irisreply::image_reply_command;
use crate::bot::types::{ImageReplyCommand, MessageContext, ReplyReceipt};
use crate::platform::digest::sha256;
use crate::platform::errorchain::Chain;

const READ: &str = include_str!("../queries/read_command_reply.sql");
const INSERT: &str = include_str!("../queries/insert_command_reply.sql");

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoredDelivery {
    Prepared(ImageReplyCommand),
    Delivered,
    Unknown,
    Failed,
}

fn terminal(state: &str) -> sqlitedb::rusqlite::Result<Option<StoredDelivery>> {
    match state {
        "handoff_completed" => Ok(Some(StoredDelivery::Delivered)),
        "outcome_unknown" => Ok(Some(StoredDelivery::Unknown)),
        "failed" => Ok(Some(StoredDelivery::Failed)),
        "prepared" => Ok(None),
        _ => Err(sqlitedb::rusqlite::Error::InvalidQuery),
    }
}

impl ReplyReceipt {
    fn require_owner(&self, tx: &crate::storage::statedb::Tx<'_>) -> Result<(), Error> {
        if let Some(claim) = &self.claim
            && claim
                .current_id(tx, &self.canonical_message_id, tx.now_ms())
                .map_err(|error| Error::Storage(format!("check emoticon inbox claim: {error}")))?
                .is_none()
        {
            return Err(Error::Storage("emoticon inbox claim lost".into()));
        }
        Ok(())
    }
}

fn read(connection: &Connection, meta: &ReplyReceipt) -> Result<Option<StoredDelivery>, Error> {
    connection
        .query_row(READ, [&meta.canonical_message_id], |row| {
            let room: String = row.get(0)?;
            let user: String = row.get(1)?;
            if room != meta.room_id || user != meta.user_id {
                return Err(sqlitedb::rusqlite::Error::InvalidQuery);
            }
            if let Some(delivery) = terminal(&row.get::<_, String>(6)?)? {
                return Ok(delivery);
            }
            let data: Vec<u8> = row.get(4)?;
            let digest: Vec<u8> = row.get(5)?;
            if digest.as_slice() != sha256(&data) {
                return Err(sqlitedb::rusqlite::Error::InvalidQuery);
            }
            Ok(StoredDelivery::Prepared(ImageReplyCommand {
                room_id: room,
                thread_id: String::new(),
                client_request_id: row.get(2)?,
                mime_type: row.get(3)?,
                image_data: Bytes::from(data),
            }))
        })
        .optional()
        .map_err(|error| Error::Storage(format!("read emoticon delivery: {error}")))
}

impl Store {
    pub async fn load_delivery(
        &self,
        meta: &MessageContext,
    ) -> Result<Option<StoredDelivery>, Error> {
        let meta = ReplyReceipt::from(meta);
        self.shared
            .db
            .read(move |connection| read(connection, &meta))
            .await
    }

    pub async fn prepare_delivery(
        &self,
        meta: &MessageContext,
        image: &SelectedImage,
    ) -> Result<StoredDelivery, Error> {
        let command = image_reply_command(
            meta,
            Bytes::from_owner(image.data.clone()),
            image.content_type.to_owned(),
        );
        let meta = ReplyReceipt::from(meta);
        let image = image.clone();
        self.shared
            .db
            .write(WriteOptions::default(), move |tx| {
                meta.require_owner(tx)?;
                tx.execute(
                    INSERT,
                    params![
                        meta.canonical_message_id,
                        meta.room_id,
                        meta.user_id,
                        image.pack,
                        image.revision,
                        image.key,
                        sha256(&command.image_data).as_slice(),
                        command.client_request_id,
                        command.mime_type,
                        command.image_data.as_ref(),
                        tx.now_ms()
                    ],
                )
                .map_err(|error| Error::Storage(format!("prepare emoticon delivery: {error}")))?;
                read(tx, &meta)?.ok_or(Error::MissingBlob)
            })
            .await
            .map_err(|error| {
                Error::Storage(format!("prepare emoticon delivery: {}", Chain(&error)))
            })
    }

    pub async fn settle_delivery(
        &self,
        meta: &MessageContext,
        state: &'static str,
    ) -> Result<StoredDelivery, Error> {
        let meta = ReplyReceipt::from(meta);
        self.shared
            .db
            .write(WriteOptions::default(), move |tx| {
                meta.require_owner(tx)?;
                tx.execute(
                    include_str!("../queries/settle_command_reply.sql"),
                    params![meta.canonical_message_id, state],
                )
                .map_err(|error| Error::Storage(format!("settle emoticon delivery: {error}")))?;
                read(tx, &meta)?.ok_or(Error::MissingBlob)
            })
            .await
            .map_err(|error| Error::Storage(format!("settle emoticon delivery: {}", Chain(&error))))
    }
}
