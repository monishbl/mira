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

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( LinkEvent_Status value)?  status,TResult Function( LinkEvent_Message value)?  message,TResult Function( LinkEvent_Art value)?  art,TResult Function( LinkEvent_Reset value)?  reset,TResult Function( LinkEvent_Media value)?  media,TResult Function( LinkEvent_PcKey value)?  pcKey,required TResult orElse(),}){
final _that = this;
switch (_that) {
case LinkEvent_Status() when status != null:
return status(_that);case LinkEvent_Message() when message != null:
return message(_that);case LinkEvent_Art() when art != null:
return art(_that);case LinkEvent_Reset() when reset != null:
return reset(_that);case LinkEvent_Media() when media != null:
return media(_that);case LinkEvent_PcKey() when pcKey != null:
return pcKey(_that);case _:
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

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( LinkEvent_Status value)  status,required TResult Function( LinkEvent_Message value)  message,required TResult Function( LinkEvent_Art value)  art,required TResult Function( LinkEvent_Reset value)  reset,required TResult Function( LinkEvent_Media value)  media,required TResult Function( LinkEvent_PcKey value)  pcKey,}){
final _that = this;
switch (_that) {
case LinkEvent_Status():
return status(_that);case LinkEvent_Message():
return message(_that);case LinkEvent_Art():
return art(_that);case LinkEvent_Reset():
return reset(_that);case LinkEvent_Media():
return media(_that);case LinkEvent_PcKey():
return pcKey(_that);}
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

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( LinkEvent_Status value)?  status,TResult? Function( LinkEvent_Message value)?  message,TResult? Function( LinkEvent_Art value)?  art,TResult? Function( LinkEvent_Reset value)?  reset,TResult? Function( LinkEvent_Media value)?  media,TResult? Function( LinkEvent_PcKey value)?  pcKey,}){
final _that = this;
switch (_that) {
case LinkEvent_Status() when status != null:
return status(_that);case LinkEvent_Message() when message != null:
return message(_that);case LinkEvent_Art() when art != null:
return art(_that);case LinkEvent_Reset() when reset != null:
return reset(_that);case LinkEvent_Media() when media != null:
return media(_that);case LinkEvent_PcKey() when pcKey != null:
return pcKey(_that);case _:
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

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String? active,  bool usb,  bool lan,  String? host)?  status,TResult Function( String json)?  message,TResult Function( String key,  Uint8List bytes)?  art,TResult Function()?  reset,TResult Function( int stream,  Uint8List bytes)?  media,TResult Function( Uint8List key)?  pcKey,required TResult orElse(),}) {final _that = this;
switch (_that) {
case LinkEvent_Status() when status != null:
return status(_that.active,_that.usb,_that.lan,_that.host);case LinkEvent_Message() when message != null:
return message(_that.json);case LinkEvent_Art() when art != null:
return art(_that.key,_that.bytes);case LinkEvent_Reset() when reset != null:
return reset();case LinkEvent_Media() when media != null:
return media(_that.stream,_that.bytes);case LinkEvent_PcKey() when pcKey != null:
return pcKey(_that.key);case _:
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

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String? active,  bool usb,  bool lan,  String? host)  status,required TResult Function( String json)  message,required TResult Function( String key,  Uint8List bytes)  art,required TResult Function()  reset,required TResult Function( int stream,  Uint8List bytes)  media,required TResult Function( Uint8List key)  pcKey,}) {final _that = this;
switch (_that) {
case LinkEvent_Status():
return status(_that.active,_that.usb,_that.lan,_that.host);case LinkEvent_Message():
return message(_that.json);case LinkEvent_Art():
return art(_that.key,_that.bytes);case LinkEvent_Reset():
return reset();case LinkEvent_Media():
return media(_that.stream,_that.bytes);case LinkEvent_PcKey():
return pcKey(_that.key);}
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

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String? active,  bool usb,  bool lan,  String? host)?  status,TResult? Function( String json)?  message,TResult? Function( String key,  Uint8List bytes)?  art,TResult? Function()?  reset,TResult? Function( int stream,  Uint8List bytes)?  media,TResult? Function( Uint8List key)?  pcKey,}) {final _that = this;
switch (_that) {
case LinkEvent_Status() when status != null:
return status(_that.active,_that.usb,_that.lan,_that.host);case LinkEvent_Message() when message != null:
return message(_that.json);case LinkEvent_Art() when art != null:
return art(_that.key,_that.bytes);case LinkEvent_Reset() when reset != null:
return reset();case LinkEvent_Media() when media != null:
return media(_that.stream,_that.bytes);case LinkEvent_PcKey() when pcKey != null:
return pcKey(_that.key);case _:
  return null;

}
}

}

/// @nodoc


class LinkEvent_Status extends LinkEvent {
  const LinkEvent_Status({this.active, required this.usb, required this.lan, this.host}): super._();
  

 final  String? active;
 final  bool usb;
 final  bool lan;
 final  String? host;

/// Create a copy of LinkEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$LinkEvent_StatusCopyWith<LinkEvent_Status> get copyWith => _$LinkEvent_StatusCopyWithImpl<LinkEvent_Status>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is LinkEvent_Status&&(identical(other.active, active) || other.active == active)&&(identical(other.usb, usb) || other.usb == usb)&&(identical(other.lan, lan) || other.lan == lan)&&(identical(other.host, host) || other.host == host));
}


@override
int get hashCode {
    return Object.hash(runtimeType,active,usb,lan,host);
}

@override
String toString() {
    return 'LinkEvent.status(active: $active, usb: $usb, lan: $lan, host: $host)';
}


}

/// @nodoc
abstract mixin class $LinkEvent_StatusCopyWith<$Res> implements $LinkEventCopyWith<$Res> {
  factory $LinkEvent_StatusCopyWith(LinkEvent_Status value, $Res Function(LinkEvent_Status) _then) = _$LinkEvent_StatusCopyWithImpl;
@useResult
$Res call({
 String? active, bool usb, bool lan, String? host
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
@pragma('vm:prefer-inline') $Res call({Object? active = freezed,Object? usb = null,Object? lan = null,Object? host = freezed,}) {
  return _then(LinkEvent_Status(
active: freezed == active ? _self.active : active // ignore: cast_nullable_to_non_nullable
as String?,usb: null == usb ? _self.usb : usb // ignore: cast_nullable_to_non_nullable
as bool,lan: null == lan ? _self.lan : lan // ignore: cast_nullable_to_non_nullable
as bool,host: freezed == host ? _self.host : host // ignore: cast_nullable_to_non_nullable
as String?,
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

// dart format on
