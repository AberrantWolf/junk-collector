use crate::routes::*;
use crate::*;
use collector_app::{
    MusicCreditEntriesQuery, MusicCreditEntry, MusicCreditPeopleQuery, MusicCreditPerson,
};

#[utoipa::path(get, path = "/api/v1/collection-types", responses((status = 200, body = Vec<ModuleDescriptor>), (status = 401)))]
pub(crate) async fn collection_types(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Json<Vec<ModuleDescriptor>>> {
    Ok(Json(state.service.collection_type_descriptors(&actor)))
}
#[derive(Deserialize, utoipa::IntoParams)]
pub(crate) struct CollectionSearchQuery {
    search: Option<String>,
    cursor: Option<String>,
    limit: Option<u16>,
    min_role: Option<u8>,
    module: Option<String>,
}

#[utoipa::path(get, path = "/api/v1/collection-search", params(CollectionSearchQuery), responses((status = 200, body = Page<PresentedCollection>), (status = 400), (status = 401)))]
pub(crate) async fn collection_search(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<CollectionSearchQuery>,
) -> ApiResult<Json<Page<PresentedCollection>>> {
    Ok(Json(
        blocking(move || {
            state.service.collections_page(
                &actor,
                query.search.as_deref().unwrap_or(""),
                query.cursor.as_deref(),
                query.limit.unwrap_or(50),
                query.min_role,
                query.module.as_deref(),
            )
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/collections/{id}", params(("id" = CollectionId, Path)), responses((status = 200, body = PresentedCollection), (status = 401), (status = 403), (status = 404)))]
pub(crate) async fn collection_detail(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<CollectionId>,
) -> ApiResult<Json<PresentedCollection>> {
    Ok(Json(
        blocking(move || state.service.presented_collection(&actor, id)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/client/collections",responses((status=200,body=Vec<collector_api_types::ClientCollection>)))]
pub(crate) async fn client_collections(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Json<Vec<collector_api_types::ClientCollection>>> {
    let curation = state.exposure.allows(state.ingress, Surface::Curation);
    let mut values = blocking(move || state.service.listening_collections(&actor)).await?;
    for collection in &mut values {
        collection.can_edit_playlists &= curation;
    }
    Ok(Json(values))
}
#[utoipa::path(get,path="/api/v1/client/albums",params(("collection_id"=Option<CollectionId>,Query),("search"=Option<String>,Query),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query),("revision"=Option<String>,Query),("max_bytes"=Option<u32>,Query)),responses((status=200,body=collector_api_types::ClientAlbumPage)))]
pub(crate) async fn client_albums(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<BrowseQuery>,
) -> ApiResult<Json<collector_api_types::ClientAlbumPage>> {
    Ok(Json(
        blocking(move || state.service.listening_albums(&actor, query)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/items/{item}/client-tracks",params(("item"=ItemId,Path),("revision"=Option<String>,Query),("cursor"=Option<u32>,Query),("max_bytes"=Option<u32>,Query)),responses((status=200,body=collector_api_types::TrackPage),(status=403),(status=409)))]
pub(crate) async fn client_music_tracks(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(item): Path<ItemId>,
    Query(query): Query<collector_api_types::TrackPageQuery>,
) -> ApiResult<Json<collector_api_types::TrackPage>> {
    Ok(Json(
        blocking(move || state.service.library_tracks(&actor, item, query)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/items/{item}/client-tracks/summary",params(("item"=ItemId,Path)),responses((status=200,body=collector_api_types::TrackSummary),(status=403)))]
pub(crate) async fn client_track_summary(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(item): Path<ItemId>,
) -> ApiResult<Json<collector_api_types::TrackSummary>> {
    Ok(Json(
        blocking(move || state.service.library_track_summary(&actor, item)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/library/summary",params(("collection_id"=Option<CollectionId>,Query),("search"=Option<String>,Query),("filter"=inline(Option<BrowseFilter>),Query)),responses((status=200,body=collector_api_types::CatalogSummary),(status=403),(status=409)))]
pub(crate) async fn library_summary(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<BrowseQuery>,
) -> ApiResult<Json<collector_api_types::CatalogSummary>> {
    Ok(Json(
        blocking(move || state.service.library_summary(&actor, query)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/client/library",params(("collection_id"=Option<CollectionId>,Query),("search"=Option<String>,Query)),responses((status=200,body=collector_api_types::CatalogSummary),(status=403),(status=409)))]
pub(crate) async fn client_library_summary(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(mut query): Query<BrowseQuery>,
) -> ApiResult<Json<collector_api_types::CatalogSummary>> {
    query.listening_only = true;
    Ok(Json(
        blocking(move || state.service.library_summary(&actor, query)).await?,
    ))
}
#[derive(Deserialize)]
pub(crate) struct AlbumPlaybackQuery {
    source: Option<RepresentationId>,
}
#[utoipa::path(get,path="/api/v1/items/{item}/client-playback",params(("item"=ItemId,Path),("source"=Option<RepresentationId>,Query)),responses((status=200,body=collector_api_types::AlbumPlaybackSnapshot),(status=403)))]
pub(crate) async fn client_album_playback(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(item): Path<ItemId>,
    Query(query): Query<AlbumPlaybackQuery>,
) -> ApiResult<Json<collector_api_types::AlbumPlaybackSnapshot>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .album_playback_snapshot(&actor, item, query.source)
        })
        .await?,
    ))
}
#[utoipa::path(get, path = "/api/v1/collections/{collection}/music-search", params(("collection" = CollectionId, Path), ("search" = Option<String>, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status=200,body=Page<MusicSearchHit>),(status=403)))]
pub(crate) async fn music_search(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(collection): Path<CollectionId>,
    Query(query): Query<MusicSearchQuery>,
) -> ApiResult<Json<Page<MusicSearchHit>>> {
    Ok(Json(
        blocking(move || state.service.music_search(&actor, collection, query)).await?,
    ))
}
#[utoipa::path(get, path = "/api/v1/collections/{collection}/music-credits", params(("collection" = CollectionId, Path), ("role" = Option<String>, Query), ("search" = Option<String>, Query), ("limit" = Option<u16>, Query), ("offset" = Option<u32>, Query)), responses((status=200,body=Page<MusicCreditPerson>),(status=403)))]
pub(crate) async fn music_credit_people(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(collection): Path<CollectionId>,
    Query(query): Query<MusicCreditPeopleQuery>,
) -> ApiResult<Json<Page<MusicCreditPerson>>> {
    Ok(Json(
        blocking(move || state.service.music_credit_people(&actor, collection, query)).await?,
    ))
}
#[utoipa::path(get, path = "/api/v1/collections/{collection}/music-credits/entries", params(("collection" = CollectionId, Path), ("person_key" = String, Query), ("role" = Option<String>, Query), ("include_same_name" = Option<bool>, Query), ("limit" = Option<u16>, Query), ("offset" = Option<u32>, Query)), responses((status=200,body=Page<MusicCreditEntry>),(status=403)))]
pub(crate) async fn music_credit_entries(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(collection): Path<CollectionId>,
    Query(query): Query<MusicCreditEntriesQuery>,
) -> ApiResult<Json<Page<MusicCreditEntry>>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .music_credit_entries(&actor, collection, query)
        })
        .await?,
    ))
}
#[derive(Deserialize)]
pub(crate) struct LibraryRefreshQuery {
    row_ids: Option<String>,
    membership_revision: Option<String>,
}

#[utoipa::path(get, path = "/api/v1/library", params(("sort" = inline(Option<BrowseSort>), Query), ("filter" = inline(Option<BrowseFilter>), Query), ("collection_id" = Option<CollectionId>, Query), ("search" = Option<String>, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query), ("revision"=Option<String>,Query), ("max_bytes"=Option<u32>,Query), ("row_ids" = Option<String>, Query, description="Comma-separated IDs for refreshing up to 50 visible rows"), ("membership_revision" = Option<String>, Query, description="Required when refreshing visible rows")), responses((status = 200, body = collector_app::LibraryPage), (status = 401), (status = 409)))]
pub(crate) async fn library_entries(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<BrowseQuery>,
    Query(refresh): Query<LibraryRefreshQuery>,
) -> ApiResult<Json<collector_app::LibraryPage>> {
    // Only a listener that serves curation (Review, the entry's fixes) says
    // what needs a curator; the browsing listener shows plain rows.
    let curation = state.exposure.allows(state.ingress, Surface::Curation);
    Ok(Json(
        blocking(
            move || match (refresh.row_ids, refresh.membership_revision) {
                (None, None) => state
                    .service
                    .library_entries_for_listener(&actor, query, curation),
                (Some(ids), Some(revision)) if ids.len() <= 50 * 37 => {
                    let ids = ids
                        .split(',')
                        .map(|id| {
                            id.parse()
                                .map_err(|_| Error::Invalid("invalid Library row ID".into()))
                        })
                        .collect::<collector_core::Result<Vec<ItemId>>>()?;
                    state
                        .service
                        .refresh_library_rows(&actor, query, ids, &revision, curation)
                }
                _ => Err(Error::Invalid(
                    "row IDs and membership revision are required together".into(),
                )),
            },
        )
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items", params(("sort" = inline(Option<BrowseSort>), Query), ("filter" = inline(Option<BrowseFilter>), Query), ("collection_id" = Option<CollectionId>, Query), ("search" = Option<String>, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<PresentedItem>), (status = 401)))]
pub(crate) async fn browse(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<BrowseQuery>,
) -> ApiResult<Json<Page<PresentedItem>>> {
    Ok(Json(
        blocking(move || state.service.browse_presented(&actor, query)).await?,
    ))
}
#[utoipa::path(get, path = "/api/v1/items/{id}", params(("id" = ItemId, Path)), responses((status = 200, body = PresentedItem), (status = 403), (status = 404)))]
pub(crate) async fn item(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<PresentedItem>> {
    Ok(Json(
        blocking(move || state.service.item_presented(&actor, id)).await?,
    ))
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(crate) struct JobAccepted {
    pub(crate) job_id: JobId,
}

#[utoipa::path(get,path="/api/v1/items/{id}/album-group-proposals",params(("id"=ItemId,Path),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query)),responses((status=200,body=Page<PresentedItem>),(status=403)))]
pub(crate) async fn album_group_proposals(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
    Query(query): Query<IntakePageQuery>,
) -> ApiResult<Json<Page<PresentedItem>>> {
    let after = query
        .cursor
        .map(|v| v.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid grouping cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .album_group_proposals(&actor, id, after, query.limit.unwrap_or(25))
        })
        .await?,
    ))
}

#[utoipa::path(post, path="/api/v1/album-groups/preview", request_body=collector_app::PreviewAlbumGroup, responses((status=200,body=collector_app::AlbumGroupPreview),(status=403),(status=409)))]
pub(crate) async fn preview_album_group(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Json(command): Json<collector_app::PreviewAlbumGroup>,
) -> ApiResult<Json<collector_app::AlbumGroupPreview>> {
    Ok(Json(
        blocking(move || state.service.preview_album_group(&actor, command)).await?,
    ))
}
#[utoipa::path(post, path="/api/v1/album-groups", params(("Idempotency-Key"=String,Header)),request_body=collector_app::ConfirmAlbumGroup, responses((status=200,body=collector_app::AlbumGroupResult),(status=403),(status=409)))]
pub(crate) async fn confirm_album_group(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<collector_app::ConfirmAlbumGroup>,
) -> ApiResult<Json<collector_app::AlbumGroupResult>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.confirm_album_group(&actor, command, &context)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/album-groups/{id}/undo",params(("id"=TransactionId,Path)),responses((status=200,body=collector_app::AlbumGroupUndo),(status=403)))]
pub(crate) async fn album_group_undo(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<TransactionId>,
) -> ApiResult<Json<collector_app::AlbumGroupUndo>> {
    Ok(Json(
        blocking(move || state.service.album_group_undo(&actor, id)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/album-groups/{id}/undo",params(("id"=TransactionId,Path),("Idempotency-Key"=String,Header)),responses((status=200,body=collector_app::AlbumGroupResult),(status=403),(status=409)))]
pub(crate) async fn undo_album_group(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<TransactionId>,
) -> ApiResult<Json<collector_app::AlbumGroupResult>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.undo_album_group(&actor, id, &context)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/saved-formats", params(("collection_id" = Option<CollectionId>, Query), ("item_id" = Option<ItemId>, Query), ("search" = Option<String>, Query), ("format" = Option<String>, Query, description = "flac or opus:<kbps>"), ("requested_by" = Option<String>, Query, description = "track, album, batch or import_setting"), ("partial_only" = Option<bool>, Query), ("several_opus" = Option<bool>, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = collector_app::SavedFormatsPage), (status = 401), (status = 403)))]
pub(crate) async fn saved_formats(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<collector_app::SavedFormatsQuery>,
) -> ApiResult<Json<collector_app::SavedFormatsPage>> {
    Ok(Json(
        blocking(move || state.service.saved_formats(&actor, query)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/saved-formats/remove", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::RemoveSavedFormat, responses((status = 200, body = collector_app::SavedFormatRemoval), (status = 403), (status = 409), (status = 422)))]
pub(crate) async fn remove_saved_format(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<collector_app::RemoveSavedFormat>,
) -> ApiResult<Json<collector_app::SavedFormatRemoval>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .remove_saved_format(&actor, id, command, &context)
        })
        .await?,
    ))
}
