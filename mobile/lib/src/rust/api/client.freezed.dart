// GENERATED CODE - DO NOT MODIFY BY HAND
// coverage:ignore-file
// ignore_for_file: type=lint, type=warning, deprecated_member_use, deprecated_member_use_from_same_package
// ignore_for_file: unused_element, deprecated_member_use, deprecated_member_use_from_same_package, use_function_type_syntax_for_parameters, unnecessary_const, avoid_init_to_null, invalid_override_different_default_values_named, prefer_expression_function_bodies, annotate_overrides, invalid_annotation_target, unnecessary_question_mark

part of 'client.dart';

// **************************************************************************
// FreezedGenerator
// **************************************************************************

// GENERATED CODE - DO NOT MODIFY BY HAND
// dart format off
T _$identity<T>(T value) => value;
/// @nodoc
mixin _$LinkEvent {





@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
    return 'LinkEvent()';
}


}

/// @nodoc
class $LinkEventCopyWith<$Res>  {
$LinkEventCopyWith(LinkEvent _, $Res Function(LinkEvent) __);
}


/// Adds pattern-matching-related methods to [LinkEvent].
extension LinkEventPatterns on LinkEvent {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( LinkEvent_Status value)?  status,TResult Function( LinkEvent_Message value)?  message,TResult Function( LinkEvent_Art value)?  art,TResult Function( LinkEvent_Reset value)?  reset,TResult Function( LinkEvent_Media value)?  media,TResult Function( LinkEvent_PcKey value)?  pcKey,TResult Function( LinkEvent_Pairing value)?  pairing,TResult Function( LinkEvent_PairResult value)?  pairResult,TResult Function( LinkEvent_Files value)?  files,TResult Function( LinkEvent_FileOffer value)?  fileOffer,TResult Function( LinkEvent_FileReceived value)?  fileReceived,TResult Function( LinkEvent_FileDiscard value)?  fileDiscard,TResult Function( LinkEvent_FileText value)?  fileText,required TResult orElse(),}){
final _that = this;
switch (_that) {
case LinkEvent_Status() when status != null:
return status(_that);case LinkEvent_Message() when message != null:
return message(_that);case LinkEvent_Art() when art != null:
return art(_that);case LinkEvent_Reset() when reset != null:
return reset(_that);case LinkEvent_Media() when media != null:
return media(_that);case LinkEvent_PcKey() when pcKey != null:
return pcKey(_that);case LinkEvent_Pairing() when pairing != null:
return pairing(_that);case LinkEvent_PairResult() when pairResult != null:
return pairResult(_that);case LinkEvent_Files() when files != null:
return files(_that);case LinkEvent_FileOffer() when fileOffer != null:
return fileOffer(_that);case LinkEvent_FileReceived() when fileReceived != null:
return fileReceived(_that);case LinkEvent_FileDiscard() when fileDiscard != null:
return fileDiscard(_that);case LinkEvent_FileText() when fileText != null:
return fileText(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( LinkEvent_Status value)  status,required TResult Function( LinkEvent_Message value)  message,required TResult Function( LinkEvent_Art value)  art,required TResult Function( LinkEvent_Reset value)  reset,required TResult Function( LinkEvent_Media value)  media,required TResult Function( LinkEvent_PcKey value)  pcKey,required TResult Function( LinkEvent_Pairing value)  pairing,required TResult Function( LinkEvent_PairResult value)  pairResult,required TResult Function( LinkEvent_Files value)  files,required TResult Function( LinkEvent_FileOffer value)  fileOffer,required TResult Function( LinkEvent_FileReceived value)  fileReceived,required TResult Function( LinkEvent_FileDiscard value)  fileDiscard,required TResult Function( LinkEvent_FileText value)  fileText,}){
final _that = this;
switch (_that) {
case LinkEvent_Status():
return status(_that);case LinkEvent_Message():
return message(_that);case LinkEvent_Art():
return art(_that);case LinkEvent_Reset():
return reset(_that);case LinkEvent_Media():
return media(_that);case LinkEvent_PcKey():
return pcKey(_that);case LinkEvent_Pairing():
return pairing(_that);case LinkEvent_PairResult():
return pairResult(_that);case LinkEvent_Files():
return files(_that);case LinkEvent_FileOffer():
return fileOffer(_that);case LinkEvent_FileReceived():
return fileReceived(_that);case LinkEvent_FileDiscard():
return fileDiscard(_that);case LinkEvent_FileText():
return fileText(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( LinkEvent_Status value)?  status,TResult? Function( LinkEvent_Message value)?  message,TResult? Function( LinkEvent_Art value)?  art,TResult? Function( LinkEvent_Reset value)?  reset,TResult? Function( LinkEvent_Media value)?  media,TResult? Function( LinkEvent_PcKey value)?  pcKey,TResult? Function( LinkEvent_Pairing value)?  pairing,TResult? Function( LinkEvent_PairResult value)?  pairResult,TResult? Function( LinkEvent_Files value)?  files,TResult? Function( LinkEvent_FileOffer value)?  fileOffer,TResult? Function( LinkEvent_FileReceived value)?  fileReceived,TResult? Function( LinkEvent_FileDiscard value)?  fileDiscard,TResult? Function( LinkEvent_FileText value)?  fileText,}){
final _that = this;
switch (_that) {
case LinkEvent_Status() when status != null:
return status(_that);case LinkEvent_Message() when message != null:
return message(_that);case LinkEvent_Art() when art != null:
return art(_that);case LinkEvent_Reset() when reset != null:
return reset(_that);case LinkEvent_Media() when media != null:
return media(_that);case LinkEvent_PcKey() when pcKey != null:
return pcKey(_that);case LinkEvent_Pairing() when pairing != null:
return pairing(_that);case LinkEvent_PairResult() when pairResult != null:
return pairResult(_that);case LinkEvent_Files() when files != null:
return files(_that);case LinkEvent_FileOffer() when fileOffer != null:
return fileOffer(_that);case LinkEvent_FileReceived() when fileReceived != null:
return fileReceived(_that);case LinkEvent_FileDiscard() when fileDiscard != null:
return fileDiscard(_that);case LinkEvent_FileText() when fileText != null:
return fileText(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String? active,  bool usb,  bool lan,  String? host,  bool tether,  String lanVia)?  status,TResult Function( String json)?  message,TResult Function( String key,  Uint8List bytes)?  art,TResult Function()?  reset,TResult Function( int stream,  Uint8List bytes)?  media,TResult Function( Uint8List key)?  pcKey,TResult Function( String code,  String host,  String os,  String fingerprint,  String path,  int expiresIn)?  pairing,TResult Function( bool ok,  String reason)?  pairResult,TResult Function( String json)?  files,TResult Function( PlatformInt64 id,  String name,  PlatformInt64 size,  String mime)?  fileOffer,TResult Function( PlatformInt64 id,  String name,  String mime,  PlatformInt64 size,  String path)?  fileReceived,TResult Function( PlatformInt64 id,  String path)?  fileDiscard,TResult Function( PlatformInt64 id,  String text)?  fileText,required TResult orElse(),}) {final _that = this;
switch (_that) {
case LinkEvent_Status() when status != null:
return status(_that.active,_that.usb,_that.lan,_that.host,_that.tether,_that.lanVia);case LinkEvent_Message() when message != null:
return message(_that.json);case LinkEvent_Art() when art != null:
return art(_that.key,_that.bytes);case LinkEvent_Reset() when reset != null:
return reset();case LinkEvent_Media() when media != null:
return media(_that.stream,_that.bytes);case LinkEvent_PcKey() when pcKey != null:
return pcKey(_that.key);case LinkEvent_Pairing() when pairing != null:
return pairing(_that.code,_that.host,_that.os,_that.fingerprint,_that.path,_that.expiresIn);case LinkEvent_PairResult() when pairResult != null:
return pairResult(_that.ok,_that.reason);case LinkEvent_Files() when files != null:
return files(_that.json);case LinkEvent_FileOffer() when fileOffer != null:
return fileOffer(_that.id,_that.name,_that.size,_that.mime);case LinkEvent_FileReceived() when fileReceived != null:
return fileReceived(_that.id,_that.name,_that.mime,_that.size,_that.path);case LinkEvent_FileDiscard() when fileDiscard != null:
return fileDiscard(_that.id,_that.path);case LinkEvent_FileText() when fileText != null:
return fileText(_that.id,_that.text);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String? active,  bool usb,  bool lan,  String? host,  bool tether,  String lanVia)  status,required TResult Function( String json)  message,required TResult Function( String key,  Uint8List bytes)  art,required TResult Function()  reset,required TResult Function( int stream,  Uint8List bytes)  media,required TResult Function( Uint8List key)  pcKey,required TResult Function( String code,  String host,  String os,  String fingerprint,  String path,  int expiresIn)  pairing,required TResult Function( bool ok,  String reason)  pairResult,required TResult Function( String json)  files,required TResult Function( PlatformInt64 id,  String name,  PlatformInt64 size,  String mime)  fileOffer,required TResult Function( PlatformInt64 id,  String name,  String mime,  PlatformInt64 size,  String path)  fileReceived,required TResult Function( PlatformInt64 id,  String path)  fileDiscard,required TResult Function( PlatformInt64 id,  String text)  fileText,}) {final _that = this;
switch (_that) {
case LinkEvent_Status():
return status(_that.active,_that.usb,_that.lan,_that.host,_that.tether,_that.lanVia);case LinkEvent_Message():
return message(_that.json);case LinkEvent_Art():
return art(_that.key,_that.bytes);case LinkEvent_Reset():
return reset();case LinkEvent_Media():
return media(_that.stream,_that.bytes);case LinkEvent_PcKey():
return pcKey(_that.key);case LinkEvent_Pairing():
return pairing(_that.code,_that.host,_that.os,_that.fingerprint,_that.path,_that.expiresIn);case LinkEvent_PairResult():
return pairResult(_that.ok,_that.reason);case LinkEvent_Files():
return files(_that.json);case LinkEvent_FileOffer():
return fileOffer(_that.id,_that.name,_that.size,_that.mime);case LinkEvent_FileReceived():
return fileReceived(_that.id,_that.name,_that.mime,_that.size,_that.path);case LinkEvent_FileDiscard():
return fileDiscard(_that.id,_that.path);case LinkEvent_FileText():
return fileText(_that.id,_that.text);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String? active,  bool usb,  bool lan,  String? host,  bool tether,  String lanVia)?  status,TResult? Function( String json)?  message,TResult? Function( String key,  Uint8List bytes)?  art,TResult? Function()?  reset,TResult? Function( int stream,  Uint8List bytes)?  media,TResult? Function( Uint8List key)?  pcKey,TResult? Function( String code,  String host,  String os,  String fingerprint,  String path,  int expiresIn)?  pairing,TResult? Function( bool ok,  String reason)?  pairResult,TResult? Function( String json)?  files,TResult? Function( PlatformInt64 id,  String name,  PlatformInt64 size,  String mime)?  fileOffer,TResult? Function( PlatformInt64 id,  String name,  String mime,  PlatformInt64 size,  String path)?  fileReceived,TResult? Function( PlatformInt64 id,  String path)?  fileDiscard,TResult? Function( PlatformInt64 id,  String text)?  fileText,}) {final _that = this;
switch (_that) {
case LinkEvent_Status() when status != null:
return status(_that.active,_that.usb,_that.lan,_that.host,_that.tether,_that.lanVia);case LinkEvent_Message() when message != null:
return message(_that.json);case LinkEvent_Art() when art != null:
return art(_that.key,_that.bytes);case LinkEvent_Reset() when reset != null:
return reset();case LinkEvent_Media() when media != null:
return media(_that.stream,_that.bytes);case LinkEvent_PcKey() when pcKey != null:
return pcKey(_that.key);case LinkEvent_Pairing() when pairing != null:
return pairing(_that.code,_that.host,_that.os,_that.fingerprint,_that.path,_that.expiresIn);case LinkEvent_PairResult() when pairResult != null:
return pairResult(_that.ok,_that.reason);case LinkEvent_Files() when files != null:
return files(_that.json);case LinkEvent_FileOffer() when fileOffer != null:
return fileOffer(_that.id,_that.name,_that.size,_that.mime);case LinkEvent_FileReceived() when fileReceived != null:
return fileReceived(_that.id,_that.name,_that.mime,_that.size,_that.path);case LinkEvent_FileDiscard() when fileDiscard != null:
return fileDiscard(_that.id,_that.path);case LinkEvent_FileText() when fileText != null:
return fileText(_that.id,_that.text);case _:
  return null;

}
}

}

/// @nodoc


class LinkEvent_Status extends LinkEvent {
  const LinkEvent_Status({this.active, required this.usb, required this.lan, this.host, required this.tether, required this.lanVia}): super._();
  

 final  String? active;
 final  bool usb;
 final  bool lan;
 final  String? host;
 final  bool tether;
 final  String lanVia;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_StatusCopyWith<LinkEvent_Status> get copyWith => _$LinkEvent_StatusCopyWithImpl<LinkEvent_Status>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_Status&&(identical(other.active, active) || other.active == active)&&(identical(other.usb, usb) || other.usb == usb)&&(identical(other.lan, lan) || other.lan == lan)&&(identical(other.host, host) || other.host == host)&&(identical(other.tether, tether) || other.tether == tether)&&(identical(other.lanVia, lanVia) || other.lanVia == lanVia));
}


@override
int get hashCode {
    return Object.hash(runtimeType,active,usb,lan,host,tether,lanVia);
}

@override
String toString() {
    return 'LinkEvent.status(active: $active, usb: $usb, lan: $lan, host: $host, tether: $tether, lanVia: $lanVia)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_StatusCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_StatusCopyWith(LinkEvent_Status value, $Res Function(LinkEvent_Status) _then) = _$LinkEvent_StatusCopyWithImpl;
@useResult
$Res call({
 String? active, bool usb, bool lan, String? host, bool tether, String lanVia
});




}
/// @nodoc
class _$LinkEvent_StatusCopyWithImpl<$Res>
    implements $LinkEvent_StatusCopyWith<$Res> {
  _$LinkEvent_StatusCopyWithImpl(this._self, this._then);

  final LinkEvent_Status _self;
  final $Res Function(LinkEvent_Status) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? active = freezed,Object? usb = null,Object? lan = null,Object? host = freezed,Object? tether = null,Object? lanVia = null,}) {
  return _then(LinkEvent_Status(
active: freezed == active ? _self.active : active // ignore: cast_nullable_to_non_nullable
as String?,usb: null == usb ? _self.usb : usb // ignore: cast_nullable_to_non_nullable
as bool,lan: null == lan ? _self.lan : lan // ignore: cast_nullable_to_non_nullable
as bool,host: freezed == host ? _self.host : host // ignore: cast_nullable_to_non_nullable
as String?,tether: null == tether ? _self.tether : tether // ignore: cast_nullable_to_non_nullable
as bool,lanVia: null == lanVia ? _self.lanVia : lanVia // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class LinkEvent_Message extends LinkEvent {
  const LinkEvent_Message({required this.json}): super._();
  

 final  String json;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_MessageCopyWith<LinkEvent_Message> get copyWith => _$LinkEvent_MessageCopyWithImpl<LinkEvent_Message>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_Message&&(identical(other.json, json) || other.json == json));
}


@override
int get hashCode {
    return Object.hash(runtimeType,json);
}

@override
String toString() {
    return 'LinkEvent.message(json: $json)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_MessageCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_MessageCopyWith(LinkEvent_Message value, $Res Function(LinkEvent_Message) _then) = _$LinkEvent_MessageCopyWithImpl;
@useResult
$Res call({
 String json
});




}
/// @nodoc
class _$LinkEvent_MessageCopyWithImpl<$Res>
    implements $LinkEvent_MessageCopyWith<$Res> {
  _$LinkEvent_MessageCopyWithImpl(this._self, this._then);

  final LinkEvent_Message _self;
  final $Res Function(LinkEvent_Message) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? json = null,}) {
  return _then(LinkEvent_Message(
json: null == json ? _self.json : json // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class LinkEvent_Art extends LinkEvent {
  const LinkEvent_Art({required this.key, required this.bytes}): super._();
  

 final  String key;
 final  Uint8List bytes;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_ArtCopyWith<LinkEvent_Art> get copyWith => _$LinkEvent_ArtCopyWithImpl<LinkEvent_Art>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_Art&&(identical(other.key, key) || other.key == key)&&const DeepCollectionEquality().equals(other.bytes, bytes));
}


@override
int get hashCode {
    return Object.hash(runtimeType,key,const DeepCollectionEquality().hash(bytes));
}

@override
String toString() {
    return 'LinkEvent.art(key: $key, bytes: $bytes)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_ArtCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_ArtCopyWith(LinkEvent_Art value, $Res Function(LinkEvent_Art) _then) = _$LinkEvent_ArtCopyWithImpl;
@useResult
$Res call({
 String key, Uint8List bytes
});




}
/// @nodoc
class _$LinkEvent_ArtCopyWithImpl<$Res>
    implements $LinkEvent_ArtCopyWith<$Res> {
  _$LinkEvent_ArtCopyWithImpl(this._self, this._then);

  final LinkEvent_Art _self;
  final $Res Function(LinkEvent_Art) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? key = null,Object? bytes = null,}) {
  return _then(LinkEvent_Art(
key: null == key ? _self.key : key // ignore: cast_nullable_to_non_nullable
as String,bytes: null == bytes ? _self.bytes : bytes // ignore: cast_nullable_to_non_nullable
as Uint8List,
  ));
}


}

/// @nodoc


class LinkEvent_Reset extends LinkEvent {
  const LinkEvent_Reset(): super._();
  






@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_Reset);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
    return 'LinkEvent.reset()';
}


}




/// @nodoc


class LinkEvent_Media extends LinkEvent {
  const LinkEvent_Media({required this.stream, required this.bytes}): super._();
  

 final  int stream;
 final  Uint8List bytes;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_MediaCopyWith<LinkEvent_Media> get copyWith => _$LinkEvent_MediaCopyWithImpl<LinkEvent_Media>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_Media&&(identical(other.stream, stream) || other.stream == stream)&&const DeepCollectionEquality().equals(other.bytes, bytes));
}


@override
int get hashCode {
    return Object.hash(runtimeType,stream,const DeepCollectionEquality().hash(bytes));
}

@override
String toString() {
    return 'LinkEvent.media(stream: $stream, bytes: $bytes)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_MediaCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_MediaCopyWith(LinkEvent_Media value, $Res Function(LinkEvent_Media) _then) = _$LinkEvent_MediaCopyWithImpl;
@useResult
$Res call({
 int stream, Uint8List bytes
});




}
/// @nodoc
class _$LinkEvent_MediaCopyWithImpl<$Res>
    implements $LinkEvent_MediaCopyWith<$Res> {
  _$LinkEvent_MediaCopyWithImpl(this._self, this._then);

  final LinkEvent_Media _self;
  final $Res Function(LinkEvent_Media) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? stream = null,Object? bytes = null,}) {
  return _then(LinkEvent_Media(
stream: null == stream ? _self.stream : stream // ignore: cast_nullable_to_non_nullable
as int,bytes: null == bytes ? _self.bytes : bytes // ignore: cast_nullable_to_non_nullable
as Uint8List,
  ));
}


}

/// @nodoc


class LinkEvent_PcKey extends LinkEvent {
  const LinkEvent_PcKey({required this.key}): super._();
  

 final  Uint8List key;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_PcKeyCopyWith<LinkEvent_PcKey> get copyWith => _$LinkEvent_PcKeyCopyWithImpl<LinkEvent_PcKey>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_PcKey&&const DeepCollectionEquality().equals(other.key, key));
}


@override
int get hashCode {
    return Object.hash(runtimeType,const DeepCollectionEquality().hash(key));
}

@override
String toString() {
    return 'LinkEvent.pcKey(key: $key)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_PcKeyCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_PcKeyCopyWith(LinkEvent_PcKey value, $Res Function(LinkEvent_PcKey) _then) = _$LinkEvent_PcKeyCopyWithImpl;
@useResult
$Res call({
 Uint8List key
});




}
/// @nodoc
class _$LinkEvent_PcKeyCopyWithImpl<$Res>
    implements $LinkEvent_PcKeyCopyWith<$Res> {
  _$LinkEvent_PcKeyCopyWithImpl(this._self, this._then);

  final LinkEvent_PcKey _self;
  final $Res Function(LinkEvent_PcKey) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? key = null,}) {
  return _then(LinkEvent_PcKey(
key: null == key ? _self.key : key // ignore: cast_nullable_to_non_nullable
as Uint8List,
  ));
}


}

/// @nodoc


class LinkEvent_Pairing extends LinkEvent {
  const LinkEvent_Pairing({required this.code, required this.host, required this.os, required this.fingerprint, required this.path, required this.expiresIn}): super._();
  

 final  String code;
 final  String host;
 final  String os;
 final  String fingerprint;
 final  String path;
 final  int expiresIn;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_PairingCopyWith<LinkEvent_Pairing> get copyWith => _$LinkEvent_PairingCopyWithImpl<LinkEvent_Pairing>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_Pairing&&(identical(other.code, code) || other.code == code)&&(identical(other.host, host) || other.host == host)&&(identical(other.os, os) || other.os == os)&&(identical(other.fingerprint, fingerprint) || other.fingerprint == fingerprint)&&(identical(other.path, path) || other.path == path)&&(identical(other.expiresIn, expiresIn) || other.expiresIn == expiresIn));
}


@override
int get hashCode {
    return Object.hash(runtimeType,code,host,os,fingerprint,path,expiresIn);
}

@override
String toString() {
    return 'LinkEvent.pairing(code: $code, host: $host, os: $os, fingerprint: $fingerprint, path: $path, expiresIn: $expiresIn)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_PairingCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_PairingCopyWith(LinkEvent_Pairing value, $Res Function(LinkEvent_Pairing) _then) = _$LinkEvent_PairingCopyWithImpl;
@useResult
$Res call({
 String code, String host, String os, String fingerprint, String path, int expiresIn
});




}
/// @nodoc
class _$LinkEvent_PairingCopyWithImpl<$Res>
    implements $LinkEvent_PairingCopyWith<$Res> {
  _$LinkEvent_PairingCopyWithImpl(this._self, this._then);

  final LinkEvent_Pairing _self;
  final $Res Function(LinkEvent_Pairing) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? code = null,Object? host = null,Object? os = null,Object? fingerprint = null,Object? path = null,Object? expiresIn = null,}) {
  return _then(LinkEvent_Pairing(
code: null == code ? _self.code : code // ignore: cast_nullable_to_non_nullable
as String,host: null == host ? _self.host : host // ignore: cast_nullable_to_non_nullable
as String,os: null == os ? _self.os : os // ignore: cast_nullable_to_non_nullable
as String,fingerprint: null == fingerprint ? _self.fingerprint : fingerprint // ignore: cast_nullable_to_non_nullable
as String,path: null == path ? _self.path : path // ignore: cast_nullable_to_non_nullable
as String,expiresIn: null == expiresIn ? _self.expiresIn : expiresIn // ignore: cast_nullable_to_non_nullable
as int,
  ));
}


}

/// @nodoc


class LinkEvent_PairResult extends LinkEvent {
  const LinkEvent_PairResult({required this.ok, required this.reason}): super._();
  

 final  bool ok;
 final  String reason;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_PairResultCopyWith<LinkEvent_PairResult> get copyWith => _$LinkEvent_PairResultCopyWithImpl<LinkEvent_PairResult>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_PairResult&&(identical(other.ok, ok) || other.ok == ok)&&(identical(other.reason, reason) || other.reason == reason));
}


@override
int get hashCode {
    return Object.hash(runtimeType,ok,reason);
}

@override
String toString() {
    return 'LinkEvent.pairResult(ok: $ok, reason: $reason)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_PairResultCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_PairResultCopyWith(LinkEvent_PairResult value, $Res Function(LinkEvent_PairResult) _then) = _$LinkEvent_PairResultCopyWithImpl;
@useResult
$Res call({
 bool ok, String reason
});




}
/// @nodoc
class _$LinkEvent_PairResultCopyWithImpl<$Res>
    implements $LinkEvent_PairResultCopyWith<$Res> {
  _$LinkEvent_PairResultCopyWithImpl(this._self, this._then);

  final LinkEvent_PairResult _self;
  final $Res Function(LinkEvent_PairResult) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? ok = null,Object? reason = null,}) {
  return _then(LinkEvent_PairResult(
ok: null == ok ? _self.ok : ok // ignore: cast_nullable_to_non_nullable
as bool,reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class LinkEvent_Files extends LinkEvent {
  const LinkEvent_Files({required this.json}): super._();
  

 final  String json;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_FilesCopyWith<LinkEvent_Files> get copyWith => _$LinkEvent_FilesCopyWithImpl<LinkEvent_Files>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_Files&&(identical(other.json, json) || other.json == json));
}


@override
int get hashCode {
    return Object.hash(runtimeType,json);
}

@override
String toString() {
    return 'LinkEvent.files(json: $json)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_FilesCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_FilesCopyWith(LinkEvent_Files value, $Res Function(LinkEvent_Files) _then) = _$LinkEvent_FilesCopyWithImpl;
@useResult
$Res call({
 String json
});




}
/// @nodoc
class _$LinkEvent_FilesCopyWithImpl<$Res>
    implements $LinkEvent_FilesCopyWith<$Res> {
  _$LinkEvent_FilesCopyWithImpl(this._self, this._then);

  final LinkEvent_Files _self;
  final $Res Function(LinkEvent_Files) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? json = null,}) {
  return _then(LinkEvent_Files(
json: null == json ? _self.json : json // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class LinkEvent_FileOffer extends LinkEvent {
  const LinkEvent_FileOffer({required this.id, required this.name, required this.size, required this.mime}): super._();
  

 final  PlatformInt64 id;
 final  String name;
 final  PlatformInt64 size;
 final  String mime;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_FileOfferCopyWith<LinkEvent_FileOffer> get copyWith => _$LinkEvent_FileOfferCopyWithImpl<LinkEvent_FileOffer>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_FileOffer&&(identical(other.id, id) || other.id == id)&&(identical(other.name, name) || other.name == name)&&(identical(other.size, size) || other.size == size)&&(identical(other.mime, mime) || other.mime == mime));
}


@override
int get hashCode {
    return Object.hash(runtimeType,id,name,size,mime);
}

@override
String toString() {
    return 'LinkEvent.fileOffer(id: $id, name: $name, size: $size, mime: $mime)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_FileOfferCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_FileOfferCopyWith(LinkEvent_FileOffer value, $Res Function(LinkEvent_FileOffer) _then) = _$LinkEvent_FileOfferCopyWithImpl;
@useResult
$Res call({
 PlatformInt64 id, String name, PlatformInt64 size, String mime
});




}
/// @nodoc
class _$LinkEvent_FileOfferCopyWithImpl<$Res>
    implements $LinkEvent_FileOfferCopyWith<$Res> {
  _$LinkEvent_FileOfferCopyWithImpl(this._self, this._then);

  final LinkEvent_FileOffer _self;
  final $Res Function(LinkEvent_FileOffer) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? id = null,Object? name = null,Object? size = null,Object? mime = null,}) {
  return _then(LinkEvent_FileOffer(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as PlatformInt64,name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,size: null == size ? _self.size : size // ignore: cast_nullable_to_non_nullable
as PlatformInt64,mime: null == mime ? _self.mime : mime // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class LinkEvent_FileReceived extends LinkEvent {
  const LinkEvent_FileReceived({required this.id, required this.name, required this.mime, required this.size, required this.path}): super._();
  

 final  PlatformInt64 id;
 final  String name;
 final  String mime;
 final  PlatformInt64 size;
 final  String path;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_FileReceivedCopyWith<LinkEvent_FileReceived> get copyWith => _$LinkEvent_FileReceivedCopyWithImpl<LinkEvent_FileReceived>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_FileReceived&&(identical(other.id, id) || other.id == id)&&(identical(other.name, name) || other.name == name)&&(identical(other.mime, mime) || other.mime == mime)&&(identical(other.size, size) || other.size == size)&&(identical(other.path, path) || other.path == path));
}


@override
int get hashCode {
    return Object.hash(runtimeType,id,name,mime,size,path);
}

@override
String toString() {
    return 'LinkEvent.fileReceived(id: $id, name: $name, mime: $mime, size: $size, path: $path)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_FileReceivedCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_FileReceivedCopyWith(LinkEvent_FileReceived value, $Res Function(LinkEvent_FileReceived) _then) = _$LinkEvent_FileReceivedCopyWithImpl;
@useResult
$Res call({
 PlatformInt64 id, String name, String mime, PlatformInt64 size, String path
});




}
/// @nodoc
class _$LinkEvent_FileReceivedCopyWithImpl<$Res>
    implements $LinkEvent_FileReceivedCopyWith<$Res> {
  _$LinkEvent_FileReceivedCopyWithImpl(this._self, this._then);

  final LinkEvent_FileReceived _self;
  final $Res Function(LinkEvent_FileReceived) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? id = null,Object? name = null,Object? mime = null,Object? size = null,Object? path = null,}) {
  return _then(LinkEvent_FileReceived(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as PlatformInt64,name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,mime: null == mime ? _self.mime : mime // ignore: cast_nullable_to_non_nullable
as String,size: null == size ? _self.size : size // ignore: cast_nullable_to_non_nullable
as PlatformInt64,path: null == path ? _self.path : path // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class LinkEvent_FileDiscard extends LinkEvent {
  const LinkEvent_FileDiscard({required this.id, required this.path}): super._();
  

 final  PlatformInt64 id;
 final  String path;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_FileDiscardCopyWith<LinkEvent_FileDiscard> get copyWith => _$LinkEvent_FileDiscardCopyWithImpl<LinkEvent_FileDiscard>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_FileDiscard&&(identical(other.id, id) || other.id == id)&&(identical(other.path, path) || other.path == path));
}


@override
int get hashCode {
    return Object.hash(runtimeType,id,path);
}

@override
String toString() {
    return 'LinkEvent.fileDiscard(id: $id, path: $path)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_FileDiscardCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_FileDiscardCopyWith(LinkEvent_FileDiscard value, $Res Function(LinkEvent_FileDiscard) _then) = _$LinkEvent_FileDiscardCopyWithImpl;
@useResult
$Res call({
 PlatformInt64 id, String path
});




}
/// @nodoc
class _$LinkEvent_FileDiscardCopyWithImpl<$Res>
    implements $LinkEvent_FileDiscardCopyWith<$Res> {
  _$LinkEvent_FileDiscardCopyWithImpl(this._self, this._then);

  final LinkEvent_FileDiscard _self;
  final $Res Function(LinkEvent_FileDiscard) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? id = null,Object? path = null,}) {
  return _then(LinkEvent_FileDiscard(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as PlatformInt64,path: null == path ? _self.path : path // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class LinkEvent_FileText extends LinkEvent {
  const LinkEvent_FileText({required this.id, required this.text}): super._();
  

 final  PlatformInt64 id;
 final  String text;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_FileTextCopyWith<LinkEvent_FileText> get copyWith => _$LinkEvent_FileTextCopyWithImpl<LinkEvent_FileText>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_FileText&&(identical(other.id, id) || other.id == id)&&(identical(other.text, text) || other.text == text));
}


@override
int get hashCode {
    return Object.hash(runtimeType,id,text);
}

@override
String toString() {
    return 'LinkEvent.fileText(id: $id, text: $text)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_FileTextCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_FileTextCopyWith(LinkEvent_FileText value, $Res Function(LinkEvent_FileText) _then) = _$LinkEvent_FileTextCopyWithImpl;
@useResult
$Res call({
 PlatformInt64 id, String text
});




}
/// @nodoc
class _$LinkEvent_FileTextCopyWithImpl<$Res>
    implements $LinkEvent_FileTextCopyWith<$Res> {
  _$LinkEvent_FileTextCopyWithImpl(this._self, this._then);

  final LinkEvent_FileText _self;
  final $Res Function(LinkEvent_FileText) _then;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? id = null,Object? text = null,}) {
  return _then(LinkEvent_FileText(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as PlatformInt64,text: null == text ? _self.text : text // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

// dart format on
